//! Microsoft sign-in for Outlook.com and Microsoft 365 mailboxes. Every
//! Microsoft-specific fact (endpoints, servers, claims, error codes) lives here;
//! `crate::auth`, sync and send only see the neutral traits.
//!
//! New sign-ins use Microsoft Graph REST API (`MailBackend::Graph`) over HTTPS
//! with the unified `/common/` authority and automatic personal/organization
//! entry adaptation. Legacy IMAP/SMTP registrations (`microsoft-personal-v1` /
//! `microsoft-work-v1`) remain preserved so already-saved accounts continue to
//! refresh tokens and reauthorize without breaking.
//!
//! Evaluation, registration and open questions:
//! `docs/reference/microsoft-integration.md`.
use crate::{
    accounts::types::{MicrosoftCloud, TlsMode},
    auth::{
        CheckedIdentity, IdentityEvidence, IdentityVerifier, MailEndpointPolicy, MailLoginPolicy,
        MailProtocol, MailProtocolPolicy, MailRejection, OAuthError, OAuthProvider,
        ProviderRegistration, RejectionKind, address_shaped,
    },
    net::{
        NetRoute,
        http::{HttpError, HttpReply, HttpRequest, send as http_send, sensitive_header},
    },
    secrets::SecretValue,
};
use hyper::{Method, header};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, LazyLock},
    time::Duration,
};
use url::Url;

/// Public client registered in Microsoft Entra; not a secret.
const CLIENT_ID: &str = "44a7bc3e-d9fd-4af9-90a6-a03b62013b40";
/// Custom-scheme redirect URI registered under Mobile and desktop applications in Entra.
const MOBILE_REDIRECT_URI: &str = "mailx://oauth/callback";
/// `tid` Microsoft gives every personal (consumer) account.
pub(crate) const CONSUMER_TENANT: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
pub(crate) const GRAPH_BASE_URL: &str = "https://graph.microsoft.com/v1.0";
pub(crate) const CHINA_LOGIN_BASE_URL: &str = "https://login.partner.microsoftonline.cn";
pub(crate) const CHINA_GRAPH_BASE_URL: &str = "https://microsoftgraph.chinacloudapi.cn/v1.0";
pub(crate) const CHINA_IMAP_HOST: &str = "partner.outlook.cn";
pub(crate) const CHINA_SMTP_HOST: &str = "smtp.partner.outlook.cn";
const CHINA_BYO_REG_PREFIX: &str = "ms-cn-byo-v1";
const IMAP_HOST: &str = "outlook.office365.com";
const LEGACY_IMAP_SCOPES: [&str; 6] = [
    "offline_access",
    "openid",
    "profile",
    "email",
    "https://outlook.office.com/IMAP.AccessAsUser.All",
    "https://outlook.office.com/SMTP.Send",
];
const GRAPH_SCOPES: [&str; 7] = [
    "offline_access",
    "openid",
    "profile",
    "email",
    "https://graph.microsoft.com/User.Read",
    "https://graph.microsoft.com/Mail.ReadWrite",
    "https://graph.microsoft.com/Mail.Send",
];
const CHINA_GRAPH_SCOPES: [&str; 7] = [
    "offline_access",
    "openid",
    "profile",
    "email",
    "https://microsoftgraph.chinacloudapi.cn/User.Read",
    "https://microsoftgraph.chinacloudapi.cn/Mail.ReadWrite",
    "https://microsoftgraph.chinacloudapi.cn/Mail.Send",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Audience {
    /// Outlook.com, Hotmail and Live accounts.
    Personal,
    /// Microsoft 365 work or school accounts.
    Organization,
}

/// Proves that a mailbox opens with a fresh bearer on the legacy IMAP path.
trait MailboxProof: Send + Sync {
    fn prove<'a>(
        &'a self,
        route: &'a NetRoute,
        imap: &'a MailProtocolPolicy,
        mailbox: &'a str,
        bearer: &'a SecretValue,
    ) -> Pin<Box<dyn Future<Output = Result<(), OAuthError>> + Send + 'a>>;
}
struct ImapProof;
impl MailboxProof for ImapProof {
    fn prove<'a>(
        &'a self,
        route: &'a NetRoute,
        imap: &'a MailProtocolPolicy,
        mailbox: &'a str,
        bearer: &'a SecretValue,
    ) -> Pin<Box<dyn Future<Output = Result<(), OAuthError>> + Send + 'a>> {
        Box::pin(crate::imap::prove_mailbox_access(
            route, &imap.host, imap.port, imap.tls, mailbox, bearer,
        ))
    }
}

pub(crate) struct MicrosoftLegacyProvider {
    registration: ProviderRegistration,
    audience: Audience,
}

pub(crate) struct MicrosoftGraphProvider {
    registration: ProviderRegistration,
}

fn legacy_registration(audience: Audience) -> ProviderRegistration {
    let (id, tenant, smtp_host) = match audience {
        Audience::Personal => (
            "microsoft-personal",
            "consumers",
            // Microsoft's Outlook.com settings page.
            "smtp-mail.outlook.com",
        ),
        Audience::Organization => ("microsoft-work", "organizations", "smtp.office365.com"),
    };
    let endpoint = |name: &str| {
        Url::parse(&format!(
            "https://login.microsoftonline.com/{tenant}/oauth2/v2.0/{name}"
        ))
        .expect("static Microsoft endpoint")
    };
    ProviderRegistration {
        id: id.into(),
        client_id: CLIENT_ID.into(),
        registration_id: format!("{id}-v1"),
        mail_policy: MailEndpointPolicy::ImapSmtp {
            imap: MailProtocolPolicy {
                host: IMAP_HOST.into(),
                port: 993,
                tls: TlsMode::Implicit,
                login: MailLoginPolicy::Mailbox,
            },
            smtp: MailProtocolPolicy {
                host: smtp_host.into(),
                port: 587,
                tls: TlsMode::StartTls,
                login: MailLoginPolicy::Mailbox,
            },
        },
        authorization_endpoint: endpoint("authorize"),
        token_endpoint: endpoint("token"),
        device_authorization_endpoint: Some(endpoint("devicecode")),
        // One token serves IMAP and SMTP; Microsoft takes no `resource`.
        scopes: LEGACY_IMAP_SCOPES
            .iter()
            .map(|scope| (*scope).to_owned())
            .collect(),
        resource: None,
        allowed_targets: vec![],
        // Registered as `http://localhost` / `http://127.0.0.1`, without a path.
        redirect_path: String::new(),
        mobile_redirect_uri: Some(MOBILE_REDIRECT_URI.into()),
        extra_authorize_params: vec![("prompt".into(), "select_account".into())],
        login_hint: true,
        requires_client_secret: false,
        omit_refresh_scope: false,
    }
}

fn graph_registration(audience: Audience) -> ProviderRegistration {
    let id = match audience {
        Audience::Personal => "microsoft-personal",
        Audience::Organization => "microsoft-work",
    };
    let endpoint = |name: &str| {
        Url::parse(&format!(
            "https://login.microsoftonline.com/common/oauth2/v2.0/{name}"
        ))
        .expect("static Microsoft Graph endpoint")
    };
    ProviderRegistration {
        id: id.into(),
        client_id: CLIENT_ID.into(),
        registration_id: format!("{id}-graph-v1"),
        mail_policy: MailEndpointPolicy::Graph {
            graph_base_url: Url::parse(GRAPH_BASE_URL).expect("static Microsoft Graph base URL"),
        },
        authorization_endpoint: endpoint("authorize"),
        token_endpoint: endpoint("token"),
        device_authorization_endpoint: Some(endpoint("devicecode")),
        scopes: GRAPH_SCOPES
            .iter()
            .map(|scope| (*scope).to_owned())
            .collect(),
        resource: None,
        allowed_targets: vec![],
        redirect_path: String::new(),
        mobile_redirect_uri: Some(MOBILE_REDIRECT_URI.into()),
        extra_authorize_params: vec![("prompt".into(), "select_account".into())],
        login_hint: true,
        requires_client_secret: false,
        omit_refresh_scope: false,
    }
}

impl MicrosoftLegacyProvider {
    fn new(audience: Audience) -> Self {
        Self {
            registration: legacy_registration(audience),
            audience,
        }
    }
}

impl MicrosoftGraphProvider {
    fn new(audience: Audience) -> Self {
        Self {
            registration: graph_registration(audience),
        }
    }
}

impl OAuthProvider for MicrosoftLegacyProvider {
    fn registration(&self) -> &ProviderRegistration {
        &self.registration
    }
    fn identity_verifier(&self) -> Arc<dyn IdentityVerifier> {
        Arc::new(MicrosoftLegacyVerifier {
            audience: self.audience,
            cloud: MicrosoftCloud::Global,
            imap: self
                .registration
                .mail_policy
                .imap()
                .expect("legacy Microsoft registration has IMAP policy")
                .clone(),
            proof: Arc::new(ImapProof),
        })
    }
    fn classify_rejection(&self, rejection: &MailRejection<'_>) -> Option<RejectionKind> {
        is_smtp_auth_disabled(rejection).then_some(RejectionKind::ProtocolDisabledByAdministrator)
    }
}

impl OAuthProvider for MicrosoftGraphProvider {
    fn registration(&self) -> &ProviderRegistration {
        &self.registration
    }
    fn identity_verifier(&self) -> Arc<dyn IdentityVerifier> {
        Arc::new(MicrosoftGraphVerifier {
            graph_base_url: self
                .registration
                .graph_base_url()
                .expect("Graph Microsoft registration has graph_base_url")
                .clone(),
            cloud: MicrosoftCloud::Global,
        })
    }
}

/// An organization turned SMTP AUTH off: `535 5.7.139`. IMAP only answers a
/// generic `NO AUTHENTICATE failed`, so it is never classified.
fn is_smtp_auth_disabled(rejection: &MailRejection<'_>) -> bool {
    rejection.protocol == MailProtocol::Smtp
        && rejection.smtp_code == Some(535)
        && rejection.enhanced_status == Some((5, 7, 139))
}

static PERSONAL_GRAPH: LazyLock<MicrosoftGraphProvider> =
    LazyLock::new(|| MicrosoftGraphProvider::new(Audience::Personal));
static ORGANIZATION_GRAPH: LazyLock<MicrosoftGraphProvider> =
    LazyLock::new(|| MicrosoftGraphProvider::new(Audience::Organization));
static PERSONAL_LEGACY: LazyLock<MicrosoftLegacyProvider> =
    LazyLock::new(|| MicrosoftLegacyProvider::new(Audience::Personal));
static ORGANIZATION_LEGACY: LazyLock<MicrosoftLegacyProvider> =
    LazyLock::new(|| MicrosoftLegacyProvider::new(Audience::Organization));

/// Active Microsoft entries for new sign-ins (Microsoft Graph REST API).
pub(crate) fn providers() -> [&'static dyn OAuthProvider; 2] {
    [&*PERSONAL_GRAPH, &*ORGANIZATION_GRAPH]
}

pub(crate) fn legacy_rejection_provider(provider_id: &str) -> Option<&'static dyn OAuthProvider> {
    match provider_id {
        "microsoft-personal" => Some(&*PERSONAL_LEGACY),
        "microsoft-work" => Some(&*ORGANIZATION_LEGACY),
        _ => None,
    }
}

/// Legacy Microsoft IMAP/SMTP entries preserved for already-saved accounts.
pub(crate) fn legacy_providers() -> [&'static dyn OAuthProvider; 2] {
    [&*PERSONAL_LEGACY, &*ORGANIZATION_LEGACY]
}

pub(crate) fn expected_issuer_for_cloud(cloud: MicrosoftCloud, tenant: &str) -> String {
    match cloud {
        MicrosoftCloud::Global => format!("https://login.microsoftonline.com/{tenant}/v2.0"),
        MicrosoftCloud::China21Vianet => {
            format!("https://login.partner.microsoftonline.cn/{tenant}/v2.0")
        }
    }
}

/// Validates a 21Vianet China Cloud authority segment: defaults blank/`None` to
/// `organizations` and allows only `organizations`, a non-consumer 36-char GUID
/// tenant ID, or a validated multi-label ASCII tenant domain (never `common` or
/// `consumers`).
pub(crate) fn validate_china_authority(raw: Option<&str>) -> Result<String, OAuthError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok("organizations".to_owned());
    };
    let authority = token_import::validate_authority(raw)?;
    if matches!(authority.as_str(), "common" | "consumers")
        || authority.eq_ignore_ascii_case(CONSUMER_TENANT)
    {
        return Err(OAuthError::InvalidRegistration);
    }
    Ok(authority)
}

fn china_byo_hash16(requires_client_secret: bool, authority: &str, client_id: &str) -> String {
    let secret_slug = if requires_client_secret { "sec" } else { "pub" };
    let material =
        format!("{CHINA_BYO_REG_PREFIX}|microsoft-work|{secret_slug}|{authority}|{client_id}");
    let digest = Sha256::digest(material.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

pub(crate) fn china_byo_registration_id(
    client_id: &str,
    authority: Option<&str>,
    requires_client_secret: bool,
) -> Result<String, OAuthError> {
    let client_id = token_import::validate_client_id(client_id)?;
    let authority = validate_china_authority(authority)?;
    let secret_slug = if requires_client_secret { "sec" } else { "pub" };
    let hash16 = china_byo_hash16(requires_client_secret, &authority, &client_id);
    Ok(format!(
        "{CHINA_BYO_REG_PREFIX}:{secret_slug}:{authority}:{hash16}"
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParsedChinaByoRegistrationId {
    pub(crate) requires_client_secret: bool,
    pub(crate) authority: String,
    pub(crate) hash16: String,
}

pub(crate) fn parse_china_byo_registration_id(
    provider_id: &str,
    registration_id: &str,
) -> Option<ParsedChinaByoRegistrationId> {
    if provider_id != "microsoft-work" {
        return None;
    }
    let mut parts = registration_id.split(':');
    let prefix = parts.next()?;
    let secret_slug = parts.next()?;
    let authority = parts.next()?;
    let hash16 = parts.next()?;
    if parts.next().is_some() || prefix != CHINA_BYO_REG_PREFIX {
        return None;
    }
    let requires_client_secret = match secret_slug {
        "pub" => false,
        "sec" => true,
        _ => return None,
    };
    let authority = validate_china_authority(Some(authority)).ok()?;
    if hash16.len() != 16
        || !hash16
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    Some(ParsedChinaByoRegistrationId {
        requires_client_secret,
        authority,
        hash16: hash16.to_owned(),
    })
}

pub(crate) fn is_china_byo_registration_id(provider_id: &str, registration_id: &str) -> bool {
    parse_china_byo_registration_id(provider_id, registration_id).is_some()
}

/// Builds a reviewed Microsoft 365 operated by 21Vianet (China) Graph OAuth
/// registration locked to `login.partner.microsoftonline.cn` and
/// `microsoftgraph.chinacloudapi.cn/v1.0`.
pub(crate) fn china_byo_graph_registration(
    client_id: &str,
    authority: Option<&str>,
    requires_client_secret: bool,
) -> Result<ProviderRegistration, OAuthError> {
    let client_id = token_import::validate_client_id(client_id)?;
    let authority = validate_china_authority(authority)?;
    let registration_id =
        china_byo_registration_id(&client_id, Some(&authority), requires_client_secret)?;
    let endpoint = |name: &str| {
        Url::parse(&format!(
            "{CHINA_LOGIN_BASE_URL}/{authority}/oauth2/v2.0/{name}"
        ))
        .map_err(|_| OAuthError::InvalidRegistration)
    };
    let registration = ProviderRegistration {
        id: "microsoft-work".into(),
        client_id,
        registration_id,
        mail_policy: MailEndpointPolicy::Graph {
            graph_base_url: Url::parse(CHINA_GRAPH_BASE_URL)
                .expect("static China Microsoft Graph base URL"),
        },
        authorization_endpoint: endpoint("authorize")?,
        token_endpoint: endpoint("token")?,
        device_authorization_endpoint: Some(endpoint("devicecode")?),
        scopes: CHINA_GRAPH_SCOPES
            .iter()
            .map(|scope| (*scope).to_owned())
            .collect(),
        resource: None,
        allowed_targets: vec![],
        redirect_path: String::new(),
        mobile_redirect_uri: Some(MOBILE_REDIRECT_URI.into()),
        extra_authorize_params: vec![("prompt".into(), "select_account".into())],
        login_hint: true,
        requires_client_secret,
        omit_refresh_scope: false,
    };
    registration.validate()?;
    Ok(registration)
}

pub(crate) fn reconstruct_china_byo_registration(
    provider_id: &str,
    registration_id: &str,
    client_id: &str,
) -> Result<ProviderRegistration, OAuthError> {
    let parsed = parse_china_byo_registration_id(provider_id, registration_id)
        .ok_or(OAuthError::InvalidRegistration)?;
    let normalized_client_id = token_import::validate_client_id(client_id)?;
    let expected = china_byo_hash16(
        parsed.requires_client_secret,
        &parsed.authority,
        &normalized_client_id,
    );
    if parsed.hash16 != expected {
        return Err(OAuthError::InvalidRegistration);
    }
    let reg = china_byo_graph_registration(
        &normalized_client_id,
        Some(&parsed.authority),
        parsed.requires_client_secret,
    )?;
    (reg.registration_id == registration_id)
        .then_some(reg)
        .ok_or(OAuthError::InvalidRegistration)
}

pub(crate) fn china_graph_identity_verifier() -> Arc<dyn IdentityVerifier> {
    Arc::new(MicrosoftGraphVerifier {
        graph_base_url: Url::parse(CHINA_GRAPH_BASE_URL)
            .expect("static China Microsoft Graph base URL"),
        cloud: MicrosoftCloud::China21Vianet,
    })
}

struct MicrosoftLegacyVerifier {
    audience: Audience,
    cloud: MicrosoftCloud,
    imap: MailProtocolPolicy,
    proof: Arc<dyn MailboxProof>,
}
impl IdentityVerifier for MicrosoftLegacyVerifier {
    fn check<'a>(
        &'a self,
        evidence: &'a IdentityEvidence<'a>,
        _route: &'a NetRoute,
    ) -> Pin<Box<dyn Future<Output = Result<CheckedIdentity, OAuthError>> + Send + 'a>> {
        Box::pin(async move {
            let claims = evidence.id_token_claims()?;
            let tenant = claims.string("tid").ok_or(OAuthError::InvalidResponse)?;
            let object = claims.string("oid").ok_or(OAuthError::InvalidResponse)?;
            if !is_guid(tenant)
                || !is_guid(object)
                || claims.issuer != expected_issuer_for_cloud(self.cloud, tenant)
            {
                return Err(OAuthError::InvalidResponse);
            }
            let consumer = tenant.eq_ignore_ascii_case(CONSUMER_TENANT);
            if self.cloud == MicrosoftCloud::China21Vianet && consumer {
                return Err(OAuthError::InvalidResponse);
            }
            match (self.audience, consumer) {
                (Audience::Personal, false) => return Err(OAuthError::UseOrganizationEntry),
                (Audience::Organization, true) => return Err(OAuthError::UsePersonalEntry),
                _ => {}
            }
            // `email` and `preferred_username` are mutable hints. They only
            // suggest which mailbox to try; the reviewed IMAP server decides.
            let hint = claims
                .string("email")
                .and_then(address_shaped)
                .or_else(|| claims.string("preferred_username").and_then(address_shaped));
            Ok(CheckedIdentity {
                issuer: claims.issuer.clone(),
                subject: format!(
                    "{}/{}",
                    tenant.to_ascii_lowercase(),
                    object.to_ascii_lowercase()
                ),
                mailbox_hint: hint,
            })
        })
    }
    fn prove_mailbox<'a>(
        &'a self,
        route: &'a NetRoute,
        bearer: &'a SecretValue,
        mailbox: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), OAuthError>> + Send + 'a>> {
        self.proof.prove(route, &self.imap, mailbox, bearer)
    }
}

pub(crate) struct MicrosoftGraphVerifier {
    pub(crate) graph_base_url: Url,
    pub(crate) cloud: MicrosoftCloud,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphMeResponse {
    mail: Option<String>,
    user_principal_name: Option<String>,
    #[serde(default)]
    other_mails: Vec<String>,
}

#[derive(Deserialize)]
struct GraphFolderIdResponse {
    id: Option<String>,
}

fn clean_mailbox_candidate(value: Option<&str>) -> Option<String> {
    let candidate = address_shaped(value?)?;
    // Exclude guest/EASI synthetic `#EXT#` UPNs such as `user_qq.com#EXT#@tenant.onmicrosoft.com`.
    if candidate.to_ascii_uppercase().contains("#EXT#") {
        return None;
    }
    Some(candidate)
}

fn graph_endpoint_url(base: &Url, suffix: &str) -> Result<Url, OAuthError> {
    let trimmed = base.as_str().trim_end_matches('/');
    Url::parse(&format!("{trimmed}{suffix}")).map_err(|_| OAuthError::InvalidRegistration)
}

fn map_http_error(error: HttpError) -> OAuthError {
    match error {
        HttpError::Timeout => OAuthError::Timeout,
        HttpError::Proxy => OAuthError::Proxy,
        HttpError::Network => OAuthError::Network,
        HttpError::TooLarge | HttpError::Invalid => OAuthError::InvalidResponse,
    }
}

async fn graph_get_with_retry(
    route: &NetRoute,
    url: &Url,
    bearer: &SecretValue,
) -> Result<HttpReply, OAuthError> {
    let auth_header = sensitive_header(&format!("Bearer {}", bearer.expose_secret()))
        .ok_or(OAuthError::InvalidResponse)?;
    for attempt in 0..2 {
        let request = HttpRequest {
            method: Method::GET,
            url,
            route,
            headers: vec![(header::AUTHORIZATION, auth_header.clone())],
            body: None,
            timeout: Duration::from_secs(20),
            max_response_bytes: 64 * 1024,
        };
        match http_send(request).await {
            Ok(response) if response.status >= 500 && attempt == 0 => {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Ok(response) => return Ok(response),
            Err(error)
                if attempt == 0 && matches!(error, HttpError::Network | HttpError::Timeout) =>
            {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(error) => return Err(map_http_error(error)),
        }
    }
    Err(OAuthError::Network)
}

impl IdentityVerifier for MicrosoftGraphVerifier {
    fn check<'a>(
        &'a self,
        evidence: &'a IdentityEvidence<'a>,
        route: &'a NetRoute,
    ) -> Pin<Box<dyn Future<Output = Result<CheckedIdentity, OAuthError>> + Send + 'a>> {
        Box::pin(async move {
            let claims = evidence.id_token_claims()?;
            let tenant = claims.string("tid").ok_or(OAuthError::InvalidResponse)?;
            let object = claims.string("oid").ok_or(OAuthError::InvalidResponse)?;
            if !is_guid(tenant)
                || !is_guid(object)
                || claims.issuer != expected_issuer_for_cloud(self.cloud, tenant)
            {
                return Err(OAuthError::InvalidResponse);
            }
            if self.cloud == MicrosoftCloud::China21Vianet
                && tenant.eq_ignore_ascii_case(CONSUMER_TENANT)
            {
                return Err(OAuthError::InvalidResponse);
            }
            let me_url = graph_endpoint_url(
                &self.graph_base_url,
                "/me?$select=mail,userPrincipalName,otherMails",
            )?;
            let me = match graph_get_with_retry(route, &me_url, evidence.access_token).await {
                Ok(response) if response.status == 200 => {
                    serde_json::from_slice::<GraphMeResponse>(&response.body).ok()
                }
                Ok(response) if response.status == 429 => return Err(OAuthError::RateLimited),
                Ok(response) if response.status >= 500 => {
                    return Err(OAuthError::ServerUnavailable);
                }
                Ok(_) => None,
                Err(error) => return Err(error),
            };
            let hint = me
                .as_ref()
                .and_then(|profile| clean_mailbox_candidate(profile.mail.as_deref()))
                .or_else(|| clean_mailbox_candidate(claims.string("email")))
                .or_else(|| {
                    me.as_ref().and_then(|profile| {
                        profile
                            .other_mails
                            .iter()
                            .find_map(|addr| clean_mailbox_candidate(Some(addr.as_str())))
                    })
                })
                .or_else(|| {
                    me.as_ref().and_then(|profile| {
                        clean_mailbox_candidate(profile.user_principal_name.as_deref())
                    })
                })
                .or_else(|| clean_mailbox_candidate(claims.string("preferred_username")));
            Ok(CheckedIdentity {
                issuer: claims.issuer.clone(),
                subject: format!(
                    "{}/{}",
                    tenant.to_ascii_lowercase(),
                    object.to_ascii_lowercase()
                ),
                mailbox_hint: hint,
            })
        })
    }

    fn prove_mailbox<'a>(
        &'a self,
        route: &'a NetRoute,
        bearer: &'a SecretValue,
        mailbox: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), OAuthError>> + Send + 'a>> {
        Box::pin(async move {
            let me_url = graph_endpoint_url(
                &self.graph_base_url,
                "/me?$select=mail,userPrincipalName,otherMails",
            )?;
            match graph_get_with_retry(route, &me_url, bearer).await {
                Ok(response) if response.status == 200 => {
                    if let Ok(profile) = serde_json::from_slice::<GraphMeResponse>(&response.body) {
                        let mut candidates = Vec::new();
                        if let Some(addr) = clean_mailbox_candidate(profile.mail.as_deref()) {
                            candidates.push(addr);
                        }
                        for other in &profile.other_mails {
                            if let Some(addr) = clean_mailbox_candidate(Some(other.as_str())) {
                                candidates.push(addr);
                            }
                        }
                        if let Some(addr) =
                            clean_mailbox_candidate(profile.user_principal_name.as_deref())
                        {
                            candidates.push(addr);
                        }
                        if !candidates.is_empty()
                            && !candidates
                                .iter()
                                .any(|candidate| candidate.eq_ignore_ascii_case(mailbox.trim()))
                        {
                            return Err(OAuthError::MailboxRefused);
                        }
                    }
                }
                Ok(response) if response.status == 429 => return Err(OAuthError::RateLimited),
                Ok(response) if response.status >= 500 => {
                    return Err(OAuthError::ServerUnavailable);
                }
                Ok(_) => {}
                Err(error) => return Err(error),
            }
            let inbox_url =
                graph_endpoint_url(&self.graph_base_url, "/me/mailFolders/inbox?$select=id")?;
            let response = graph_get_with_retry(route, &inbox_url, bearer).await?;
            match response.status {
                200 => {
                    let parsed: GraphFolderIdResponse = serde_json::from_slice(&response.body)
                        .map_err(|_| OAuthError::InvalidResponse)?;
                    if parsed.id.as_deref().is_some_and(|id| !id.trim().is_empty()) {
                        Ok(())
                    } else {
                        Err(OAuthError::InvalidResponse)
                    }
                }
                401 | 403 | 404 => Err(OAuthError::MailboxRefused),
                429 => Err(OAuthError::RateLimited),
                500..=599 => Err(OAuthError::ServerUnavailable),
                _ => Err(OAuthError::InvalidResponse),
            }
        })
    }

    fn adapt_registration(
        &self,
        current: &ProviderRegistration,
        identity: &CheckedIdentity,
    ) -> Option<ProviderRegistration> {
        if self.cloud != MicrosoftCloud::Global
            || !matches!(
                current.registration_id.as_str(),
                "microsoft-personal-graph-v1" | "microsoft-work-graph-v1"
            )
        {
            return None;
        }
        let tenant = identity.subject.split('/').next()?;
        let target_id = if tenant.eq_ignore_ascii_case(CONSUMER_TENANT) {
            "microsoft-personal"
        } else {
            "microsoft-work"
        };
        let target_registration_id = format!("{target_id}-graph-v1");
        if current.id == target_id && current.registration_id == target_registration_id {
            return None;
        }
        let mut adapted = current.clone();
        adapted.id = target_id.to_owned();
        adapted.registration_id = target_registration_id;
        Some(adapted)
    }
}

pub(crate) mod token_import;

/// The canonical hyphenated form only; `Uuid::parse_str` alone also accepts
/// braced, URN and simple spellings.
pub(crate) fn is_guid(text: &str) -> bool {
    text.len() == 36 && uuid::Uuid::parse_str(text).is_ok()
}

#[cfg(test)]
mod tests;
