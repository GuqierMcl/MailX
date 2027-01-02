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
    accounts::types::TlsMode,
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

struct MicrosoftLegacyVerifier {
    audience: Audience,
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
                || claims.issuer != format!("https://login.microsoftonline.com/{tenant}/v2.0")
            {
                return Err(OAuthError::InvalidResponse);
            }
            let consumer = tenant.eq_ignore_ascii_case(CONSUMER_TENANT);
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
                || claims.issuer != format!("https://login.microsoftonline.com/{tenant}/v2.0")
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
