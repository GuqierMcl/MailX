//! Microsoft OAuth2 imported refresh-token verification, capability probing,
//! deterministic registration reconstruction, and mailbox ownership proof.
//!
//! All Microsoft-specific authority rules, AADSTS error classification, scope
//! profiles, and Graph/IMAP proof checks live here so `crate::auth`,
//! `crate::accounts`, and `crate::app` remain brand-neutral.

use super::{
    CHINA_GRAPH_BASE_URL, CHINA_IMAP_HOST, CHINA_LOGIN_BASE_URL, CHINA_SMTP_HOST, CONSUMER_TENANT,
    GRAPH_BASE_URL, GraphFolderIdResponse, GraphMeResponse, IMAP_HOST, clean_mailbox_candidate,
    expected_issuer_for_cloud, graph_endpoint_url, graph_get_with_retry, is_guid,
    validate_china_authority,
};
use crate::{
    AppError, ErrorCode, OAuthTokenProtocolPreference, ResolvedOAuthMailProtocol,
    accounts::types::{MicrosoftCloud, OAuthReauthorizationMode, TlsMode},
    auth::{
        GrantBinding, MailEndpointPolicy, MailLoginPolicy, MailProtocolPolicy, OAuthError,
        ProviderRegistration, TokenSet, VerifiedAuthorization, address_shaped,
        exchange_refresh_for_registration,
        id_token::parse_id_token,
        transport::{ProbeEndpointError, ProbeExchangeResponse, refresh_probe},
    },
    net::NetRoute,
    providers::oauth::{OAuthGrantCapabilities, VerifiedImportedToken},
    secrets::SecretValue,
};
use sha2::{Digest, Sha256};
use std::time::Duration;
use url::Url;

const PERSONAL_PROVIDER_ID: &str = "microsoft-personal";
const WORK_PROVIDER_ID: &str = "microsoft-work";
const PERSONAL_SMTP_HOST: &str = "smtp-mail.outlook.com";
const WORK_SMTP_HOST: &str = "smtp.office365.com";
const TOKEN_REG_PREFIX: &str = "ms-token-v1";
const CHINA_TOKEN_REG_PREFIX: &str = "ms-token-cn-v1";
const VERIFY_OVERALL_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_TOKEN_PROBE_REQUESTS: usize = 6;

const GRAPH_DEFAULT_SCOPE: &str = "https://graph.microsoft.com/.default";
const OUTLOOK_DEFAULT_SCOPE: &str = "https://outlook.office.com/.default";
const GRAPH_MAIL_READ: &str = "https://graph.microsoft.com/Mail.Read";
const GRAPH_MAIL_READ_WRITE: &str = "https://graph.microsoft.com/Mail.ReadWrite";
const GRAPH_MAIL_SEND: &str = "https://graph.microsoft.com/Mail.Send";
const OUTLOOK_IMAP_SCOPE: &str = "https://outlook.office.com/IMAP.AccessAsUser.All";
const OUTLOOK_SMTP_SCOPE: &str = "https://outlook.office.com/SMTP.Send";

const CHINA_GRAPH_DEFAULT_SCOPE: &str = "https://microsoftgraph.chinacloudapi.cn/.default";
const CHINA_OUTLOOK_DEFAULT_SCOPE: &str = "https://partner.outlook.cn/.default";
const CHINA_GRAPH_MAIL_READ: &str = "https://microsoftgraph.chinacloudapi.cn/Mail.Read";
const CHINA_GRAPH_MAIL_READ_WRITE: &str = "https://microsoftgraph.chinacloudapi.cn/Mail.ReadWrite";
const CHINA_GRAPH_MAIL_SEND: &str = "https://microsoftgraph.chinacloudapi.cn/Mail.Send";
const CHINA_OUTLOOK_IMAP_SCOPE: &str = "https://partner.outlook.cn/IMAP.AccessAsUser.All";
const CHINA_OUTLOOK_SMTP_SCOPE: &str = "https://partner.outlook.cn/SMTP.Send";

/// Finite set of explicitly requestable mail capability profiles for Microsoft
/// token-imported accounts. Every profile contains only standard scopes that
/// `TokenManager::refresh_owned` can later request verbatim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MicrosoftTokenScopeProfile {
    GraphReadWriteSend,
    GraphReadSend,
    GraphReadWrite,
    GraphReadOnly,
    ImapSmtp,
    ImapOnly,
}

impl MicrosoftTokenScopeProfile {
    pub(crate) const fn slug(self) -> &'static str {
        match self {
            Self::GraphReadWriteSend => "g-rws",
            Self::GraphReadSend => "g-rs",
            Self::GraphReadWrite => "g-rw",
            Self::GraphReadOnly => "g-r",
            Self::ImapSmtp => "i-rws",
            Self::ImapOnly => "i-r",
        }
    }

    pub(crate) fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "g-rws" => Some(Self::GraphReadWriteSend),
            "g-rs" => Some(Self::GraphReadSend),
            "g-rw" => Some(Self::GraphReadWrite),
            "g-r" => Some(Self::GraphReadOnly),
            "i-rws" => Some(Self::ImapSmtp),
            "i-r" => Some(Self::ImapOnly),
            _ => None,
        }
    }

    pub(crate) const fn protocol(self) -> ResolvedOAuthMailProtocol {
        match self {
            Self::GraphReadWriteSend
            | Self::GraphReadSend
            | Self::GraphReadWrite
            | Self::GraphReadOnly => ResolvedOAuthMailProtocol::Graph,
            Self::ImapSmtp | Self::ImapOnly => ResolvedOAuthMailProtocol::ImapSmtp,
        }
    }

    pub(crate) const fn can_write(self) -> bool {
        !matches!(self, Self::GraphReadOnly | Self::GraphReadSend)
    }

    pub(crate) const fn can_send(self) -> bool {
        matches!(
            self,
            Self::GraphReadWriteSend | Self::GraphReadSend | Self::ImapSmtp
        )
    }

    /// Capability rank for `Auto` mode tie-breaking:
    /// receive+write+send (4) > receive+send (3) > receive+write (2) > receive-only (1).
    const fn rank(self) -> u8 {
        match (self.can_write(), self.can_send()) {
            (true, true) => 4,
            (false, true) => 3,
            (true, false) => 2,
            (false, false) => 1,
        }
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Global convenience wrapper used by tests")
    )]
    pub(crate) fn scopes(self) -> Vec<String> {
        self.scopes_for_cloud(MicrosoftCloud::Global)
    }

    pub(crate) fn scopes_for_cloud(self, cloud: MicrosoftCloud) -> Vec<String> {
        let (mail_rw, mail_r, mail_send, imap_scope, smtp_scope) = match cloud {
            MicrosoftCloud::Global => (
                GRAPH_MAIL_READ_WRITE,
                GRAPH_MAIL_READ,
                GRAPH_MAIL_SEND,
                OUTLOOK_IMAP_SCOPE,
                OUTLOOK_SMTP_SCOPE,
            ),
            MicrosoftCloud::China21Vianet => (
                CHINA_GRAPH_MAIL_READ_WRITE,
                CHINA_GRAPH_MAIL_READ,
                CHINA_GRAPH_MAIL_SEND,
                CHINA_OUTLOOK_IMAP_SCOPE,
                CHINA_OUTLOOK_SMTP_SCOPE,
            ),
        };
        match self {
            Self::GraphReadWriteSend => {
                vec!["offline_access".into(), mail_rw.into(), mail_send.into()]
            }
            Self::GraphReadSend => vec!["offline_access".into(), mail_r.into(), mail_send.into()],
            Self::GraphReadWrite => vec!["offline_access".into(), mail_rw.into()],
            Self::GraphReadOnly => vec!["offline_access".into(), mail_r.into()],
            Self::ImapSmtp => vec![
                "offline_access".into(),
                imap_scope.into(),
                smtp_scope.into(),
            ],
            Self::ImapOnly => vec!["offline_access".into(), imap_scope.into()],
        }
    }
}

pub(crate) fn is_microsoft_provider_id(provider_id: &str) -> bool {
    matches!(provider_id, PERSONAL_PROVIDER_ID | WORK_PROVIDER_ID)
}

fn provider_slug(provider_id: &str) -> Option<&'static str> {
    match provider_id {
        PERSONAL_PROVIDER_ID => Some("personal"),
        WORK_PROVIDER_ID => Some("work"),
        _ => None,
    }
}

/// Validates and normalizes a Microsoft Entra client ID (canonical 36-char GUID).
pub(crate) fn validate_client_id(raw: &str) -> Result<String, OAuthError> {
    let trimmed = raw.trim();
    if !is_guid(trimmed) {
        return Err(OAuthError::InvalidRegistration);
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Validates an optional client secret for confidential Microsoft Entra clients.
pub(crate) fn validate_optional_client_secret(
    raw: Option<&SecretValue>,
) -> Result<Option<SecretValue>, OAuthError> {
    let Some(secret) = raw else {
        return Ok(None);
    };
    let trimmed = secret.expose_secret().trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > 4096 || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(OAuthError::InvalidRegistration);
    }
    Ok(Some(SecretValue::new(trimmed.to_owned())))
}

/// Validates a user-supplied OAuth refresh token.
pub(crate) fn validate_refresh_token(raw: &SecretValue) -> Result<SecretValue, OAuthError> {
    let trimmed = raw.expose_secret().trim();
    if trimmed.is_empty()
        || trimmed.len() > 16384
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(OAuthError::InvalidRegistration);
    }
    Ok(SecretValue::new(trimmed.to_owned()))
}

/// Validates a Microsoft Entra authority path segment (`common`, `consumers`,
/// `organizations`, canonical GUID tenant ID, or verified multi-label ASCII domain).
pub(crate) fn validate_authority(raw: &str) -> Result<String, OAuthError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(OAuthError::InvalidRegistration);
    }
    if matches!(trimmed.as_str(), "common" | "consumers" | "organizations") || is_guid(&trimmed) {
        return Ok(trimmed);
    }
    if is_valid_tenant_domain(&trimmed) {
        return Ok(trimmed);
    }
    Err(OAuthError::InvalidRegistration)
}

fn is_valid_tenant_domain(domain: &str) -> bool {
    if domain.is_empty()
        || domain.len() > 128
        || domain == "localhost"
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
    {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let all_numeric = labels
        .iter()
        .all(|label| !label.is_empty() && label.bytes().all(|b| b.is_ascii_digit()));
    if all_numeric {
        return false;
    }
    labels.iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

const fn token_reg_prefix(cloud: MicrosoftCloud) -> &'static str {
    match cloud {
        MicrosoftCloud::Global => TOKEN_REG_PREFIX,
        MicrosoftCloud::China21Vianet => CHINA_TOKEN_REG_PREFIX,
    }
}

pub(crate) fn validate_authority_for_cloud(
    raw: &str,
    cloud: MicrosoftCloud,
) -> Result<String, OAuthError> {
    match cloud {
        MicrosoftCloud::Global => validate_authority(raw),
        MicrosoftCloud::China21Vianet => {
            if raw.trim().is_empty() {
                return Err(OAuthError::InvalidRegistration);
            }
            validate_china_authority(Some(raw))
        }
    }
}

fn registration_hash16_for_cloud(
    cloud: MicrosoftCloud,
    provider_id: &str,
    profile: MicrosoftTokenScopeProfile,
    requires_client_secret: bool,
    authority: &str,
    client_id: &str,
) -> String {
    // Note: this hash binds `client_id` and policy parameters into a deterministic
    // registration ID to catch accidental drift/corruption. It is NOT a tamper
    // boundary against someone with direct SQLite write access.
    let prefix = token_reg_prefix(cloud);
    let secret_slug = if requires_client_secret { "sec" } else { "pub" };
    let material = format!(
        "{prefix}|{provider_id}|{}|{secret_slug}|{authority}|{client_id}",
        profile.slug()
    );
    let digest = Sha256::digest(material.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

pub(crate) fn token_registration_id_for_cloud(
    cloud: MicrosoftCloud,
    provider_id: &str,
    profile: MicrosoftTokenScopeProfile,
    requires_client_secret: bool,
    authority: &str,
    client_id: &str,
) -> Result<String, OAuthError> {
    if cloud == MicrosoftCloud::China21Vianet && provider_id != WORK_PROVIDER_ID {
        return Err(OAuthError::UnsupportedProvider);
    }
    let p_slug = provider_slug(provider_id).ok_or(OAuthError::UnsupportedProvider)?;
    let authority = validate_authority_for_cloud(authority, cloud)?;
    let client_id = validate_client_id(client_id)?;
    let secret_slug = if requires_client_secret { "sec" } else { "pub" };
    let hash = registration_hash16_for_cloud(
        cloud,
        provider_id,
        profile,
        requires_client_secret,
        &authority,
        &client_id,
    );
    let prefix = token_reg_prefix(cloud);
    Ok(format!(
        "{prefix}:{p_slug}:{}:{secret_slug}:{authority}:{hash}",
        profile.slug()
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParsedTokenRegistrationId {
    pub(crate) cloud: MicrosoftCloud,
    pub(crate) provider_id: &'static str,
    pub(crate) profile: MicrosoftTokenScopeProfile,
    pub(crate) requires_client_secret: bool,
    pub(crate) authority: String,
    pub(crate) hash16: String,
}

pub(crate) fn parse_token_registration_id(
    provider_id: &str,
    registration_id: &str,
) -> Option<ParsedTokenRegistrationId> {
    let mut parts = registration_id.split(':');
    let prefix = parts.next()?;
    let p_slug = parts.next()?;
    let profile_slug = parts.next()?;
    let secret_slug = parts.next()?;
    let authority = parts.next()?;
    let hash16 = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let cloud = match prefix {
        TOKEN_REG_PREFIX => MicrosoftCloud::Global,
        CHINA_TOKEN_REG_PREFIX => MicrosoftCloud::China21Vianet,
        _ => return None,
    };
    let canonical_provider = match (cloud, p_slug) {
        (MicrosoftCloud::Global, "personal") if provider_id == PERSONAL_PROVIDER_ID => {
            PERSONAL_PROVIDER_ID
        }
        (_, "work") if provider_id == WORK_PROVIDER_ID => WORK_PROVIDER_ID,
        _ => return None,
    };
    let profile = MicrosoftTokenScopeProfile::from_slug(profile_slug)?;
    let requires_client_secret = match secret_slug {
        "pub" => false,
        "sec" => true,
        _ => return None,
    };
    let authority = validate_authority_for_cloud(authority, cloud).ok()?;
    if hash16.len() != 16
        || !hash16
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    Some(ParsedTokenRegistrationId {
        cloud,
        provider_id: canonical_provider,
        profile,
        requires_client_secret,
        authority,
        hash16: hash16.to_owned(),
    })
}

pub(crate) fn is_token_registration_id(provider_id: &str, registration_id: &str) -> bool {
    parse_token_registration_id(provider_id, registration_id).is_some()
}

pub(crate) fn is_imap_token_registration_id(provider_id: &str, registration_id: &str) -> bool {
    parse_token_registration_id(provider_id, registration_id)
        .is_some_and(|parsed| parsed.profile.protocol() == ResolvedOAuthMailProtocol::ImapSmtp)
}

pub(crate) fn grant_capabilities_for_token(
    provider_id: &str,
    registration_id: &str,
) -> Option<OAuthGrantCapabilities> {
    let parsed = parse_token_registration_id(provider_id, registration_id)?;
    Some(OAuthGrantCapabilities {
        reauthorization: OAuthReauthorizationMode::ImportedToken,
        can_send: parsed.profile.can_send(),
        can_write: parsed.profile.can_write(),
        has_custom_client_id: true,
    })
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Global convenience wrapper used by tests")
)]
pub(crate) fn custom_token_registration(
    provider_id: &str,
    profile: MicrosoftTokenScopeProfile,
    requires_client_secret: bool,
    authority: &str,
    client_id: &str,
) -> Result<ProviderRegistration, OAuthError> {
    custom_token_registration_for_cloud(
        MicrosoftCloud::Global,
        provider_id,
        profile,
        requires_client_secret,
        authority,
        client_id,
    )
}

pub(crate) fn custom_token_registration_for_cloud(
    cloud: MicrosoftCloud,
    provider_id: &str,
    profile: MicrosoftTokenScopeProfile,
    requires_client_secret: bool,
    authority: &str,
    client_id: &str,
) -> Result<ProviderRegistration, OAuthError> {
    custom_token_registration_with_endpoints(
        provider_id,
        profile,
        requires_client_secret,
        authority,
        client_id,
        &TokenImportEndpoints::for_cloud(cloud),
    )
}

fn custom_token_registration_with_endpoints(
    provider_id: &str,
    profile: MicrosoftTokenScopeProfile,
    requires_client_secret: bool,
    authority: &str,
    client_id: &str,
    endpoints: &TokenImportEndpoints,
) -> Result<ProviderRegistration, OAuthError> {
    if !is_microsoft_provider_id(provider_id) {
        return Err(OAuthError::UnsupportedProvider);
    }
    if endpoints.cloud == MicrosoftCloud::China21Vianet && provider_id != WORK_PROVIDER_ID {
        return Err(OAuthError::UnsupportedProvider);
    }
    let authority = validate_authority_for_cloud(authority, endpoints.cloud)?;
    let client_id = validate_client_id(client_id)?;
    let registration_id = token_registration_id_for_cloud(
        endpoints.cloud,
        provider_id,
        profile,
        requires_client_secret,
        &authority,
        &client_id,
    )?;
    let auth_url = endpoints.authorize_url(&authority)?;
    let token_url = endpoints.token_url(&authority)?;
    let smtp_host = endpoints.smtp_host(provider_id);
    let mail_policy = match profile.protocol() {
        ResolvedOAuthMailProtocol::Graph => MailEndpointPolicy::Graph {
            graph_base_url: endpoints.graph_base_url.clone(),
        },
        ResolvedOAuthMailProtocol::ImapSmtp => MailEndpointPolicy::ImapSmtp {
            imap: MailProtocolPolicy {
                host: endpoints.imap_host.clone(),
                port: endpoints.imap_port,
                tls: endpoints.imap_tls,
                login: MailLoginPolicy::Mailbox,
            },
            smtp: MailProtocolPolicy {
                host: smtp_host.into(),
                port: 587,
                tls: TlsMode::StartTls,
                login: MailLoginPolicy::Mailbox,
            },
        },
    };
    let registration = ProviderRegistration {
        id: provider_id.to_owned(),
        client_id,
        registration_id,
        mail_policy,
        authorization_endpoint: auth_url,
        token_endpoint: token_url,
        device_authorization_endpoint: None,
        scopes: profile.scopes_for_cloud(endpoints.cloud),
        resource: None,
        allowed_targets: vec![],
        redirect_path: String::new(),
        mobile_redirect_uri: None,
        extra_authorize_params: vec![],
        login_hint: true,
        requires_client_secret,
        omit_refresh_scope: false,
    };
    registration.validate()?;
    Ok(registration)
}

pub(crate) fn reconstruct_token_registration(
    provider_id: &str,
    registration_id: &str,
    client_id: &str,
) -> Result<ProviderRegistration, OAuthError> {
    let parsed = parse_token_registration_id(provider_id, registration_id)
        .ok_or(OAuthError::InvalidRegistration)?;
    let normalized_client_id = validate_client_id(client_id)?;
    let expected = registration_hash16_for_cloud(
        parsed.cloud,
        parsed.provider_id,
        parsed.profile,
        parsed.requires_client_secret,
        &parsed.authority,
        &normalized_client_id,
    );
    if parsed.hash16 != expected {
        return Err(OAuthError::InvalidRegistration);
    }
    let reg = custom_token_registration_for_cloud(
        parsed.cloud,
        parsed.provider_id,
        parsed.profile,
        parsed.requires_client_secret,
        &parsed.authority,
        &normalized_client_id,
    )?;
    (reg.registration_id == registration_id)
        .then_some(reg)
        .ok_or(OAuthError::InvalidRegistration)
}

/// Endpoint overrides used only in `#[cfg(test)]` loopback tests; production
/// always uses the static official Microsoft Global or 21Vianet China hosts.
#[derive(Clone)]
pub(crate) struct TokenImportEndpoints {
    pub(crate) cloud: MicrosoftCloud,
    pub(crate) login_base_url: String,
    pub(crate) graph_base_url: Url,
    pub(crate) imap_host: String,
    pub(crate) imap_port: u16,
    pub(crate) imap_tls: TlsMode,
}

impl TokenImportEndpoints {
    pub(crate) fn for_cloud(cloud: MicrosoftCloud) -> Self {
        match cloud {
            MicrosoftCloud::Global => Self {
                cloud,
                login_base_url: "https://login.microsoftonline.com".into(),
                graph_base_url: Url::parse(GRAPH_BASE_URL)
                    .expect("static Microsoft Graph base URL"),
                imap_host: IMAP_HOST.into(),
                imap_port: 993,
                imap_tls: TlsMode::Implicit,
            },
            MicrosoftCloud::China21Vianet => Self {
                cloud,
                login_base_url: CHINA_LOGIN_BASE_URL.into(),
                graph_base_url: Url::parse(CHINA_GRAPH_BASE_URL)
                    .expect("static China Microsoft Graph base URL"),
                imap_host: CHINA_IMAP_HOST.into(),
                imap_port: 993,
                imap_tls: TlsMode::Implicit,
            },
        }
    }

    fn smtp_host(&self, provider_id: &str) -> &'static str {
        match self.cloud {
            MicrosoftCloud::China21Vianet => CHINA_SMTP_HOST,
            MicrosoftCloud::Global => {
                if provider_id == PERSONAL_PROVIDER_ID {
                    PERSONAL_SMTP_HOST
                } else {
                    WORK_SMTP_HOST
                }
            }
        }
    }

    fn authorize_url(&self, authority: &str) -> Result<Url, OAuthError> {
        let base = self.login_base_url.trim_end_matches('/');
        Url::parse(&format!("{base}/{authority}/oauth2/v2.0/authorize"))
            .map_err(|_| OAuthError::InvalidRegistration)
    }

    fn token_url(&self, authority: &str) -> Result<Url, OAuthError> {
        let base = self.login_base_url.trim_end_matches('/');
        Url::parse(&format!("{base}/{authority}/oauth2/v2.0/token"))
            .map_err(|_| OAuthError::InvalidRegistration)
    }
}

pub(crate) struct VerifyMicrosoftTokenParams<'a> {
    pub(crate) cloud: MicrosoftCloud,
    pub(crate) provider_id: &'a str,
    pub(crate) email_address: &'a str,
    pub(crate) client_id: &'a str,
    pub(crate) refresh_token: &'a SecretValue,
    pub(crate) client_secret: Option<&'a SecretValue>,
    pub(crate) protocol: OAuthTokenProtocolPreference,
    pub(crate) tenant: Option<&'a str>,
    pub(crate) preferred_authority: Option<&'a str>,
    pub(crate) route: &'a NetRoute,
    pub(crate) allow_provider_adaptation: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AadstsAction {
    ExpiredToken,
    InteractionRequired,
    ClientSecretError,
    InvalidClient,
    UnsupportedCloud,
    NextScopeOrProtocol,
    NextAuthority {
        prefer_consumers: bool,
        prefer_email_domain: bool,
    },
    GenericInvalid,
}

fn classify_aadsts(error: &str, error_codes: &[u32], suberror: Option<&str>) -> AadstsAction {
    // 1. Definite dead / expired / revoked refresh tokens -> stop immediately.
    if error_codes
        .iter()
        .any(|c| matches!(c, 70008 | 700082 | 50173 | 700084))
    {
        return AadstsAction::ExpiredToken;
    }
    // 2. Client secret missing / wrong / expired -> highlight clientSecret field.
    if error_codes
        .iter()
        .any(|c| matches!(c, 7000218 | 7000215 | 7000222))
    {
        return AadstsAction::ClientSecretError;
    }
    // 3. SPA client ID -> unsupported client type.
    if error_codes.contains(&9002327) {
        return AadstsAction::InvalidClient;
    }
    // 4. Sovereign / 21Vianet / external tenant cloud mismatch.
    if error_codes.iter().any(|c| matches!(c, 90072 | 900382)) {
        return AadstsAction::UnsupportedCloud;
    }
    // 5. Authority / tenant mismatch -> try alternate authority if not pinned.
    if error_codes.contains(&9002331) {
        return AadstsAction::NextAuthority {
            prefer_consumers: true,
            prefer_email_domain: false,
        };
    }
    if error_codes.contains(&50194) {
        return AadstsAction::NextAuthority {
            prefer_consumers: false,
            prefer_email_domain: true,
        };
    }
    if error_codes.iter().any(|c| matches!(c, 700016 | 90002)) {
        return AadstsAction::NextAuthority {
            prefer_consumers: false,
            prefer_email_domain: false,
        };
    }
    // 6. Unconsented resource or scope -> try next scope / protocol probe.
    // Note: check 65001 BEFORE generic `consent_required` suberror so an IMAP-only
    // token failing Graph `.default` with `invalid_grant`/65001 still falls through
    // to IMAP in `Auto` mode.
    if error_codes
        .iter()
        .any(|c| matches!(c, 65001 | 70000 | 70011))
        || error == "invalid_scope"
    {
        return AadstsAction::NextScopeOrProtocol;
    }
    // 7. MFA / Conditional Access / interactive auth required.
    if error_codes
        .iter()
        .any(|c| matches!(c, 50076 | 50079 | 53003))
        || matches!(
            error,
            "interaction_required" | "consent_required" | "login_required"
        )
        || matches!(
            suberror,
            Some("interaction_required" | "consent_required" | "basic_action")
        )
    {
        return AadstsAction::InteractionRequired;
    }
    if error == "invalid_grant" {
        return AadstsAction::ExpiredToken;
    }
    if error == "invalid_client" || error == "unauthorized_client" {
        return AadstsAction::InvalidClient;
    }
    AadstsAction::GenericInvalid
}

fn action_to_app_error(action: AadstsAction, tenant_pinned: bool) -> AppError {
    match action {
        AadstsAction::ExpiredToken => AppError::new(ErrorCode::OAuthReauthorizationRequired),
        AadstsAction::InteractionRequired => AppError::new(ErrorCode::OAuthAuthorizationDenied),
        AadstsAction::ClientSecretError => AppError::validation("clientSecret"),
        AadstsAction::InvalidClient => AppError::validation("clientId"),
        AadstsAction::UnsupportedCloud => AppError::new(ErrorCode::Unsupported),
        AadstsAction::NextAuthority { .. } if tenant_pinned => AppError::validation("tenant"),
        AadstsAction::NextAuthority { .. } => AppError::validation("clientId"),
        AadstsAction::NextScopeOrProtocol => AppError::new(ErrorCode::OAuthMailboxRefused),
        AadstsAction::GenericInvalid => AppError::new(ErrorCode::OAuthInvalidResponse),
    }
}

fn oauth_to_app_error(error: OAuthError) -> AppError {
    AppError::new(match error {
        OAuthError::UnsupportedProvider | OAuthError::InvalidRegistration => ErrorCode::Unsupported,
        OAuthError::Storage => ErrorCode::StorageUnavailable,
        OAuthError::Network => ErrorCode::OAuthNetwork,
        OAuthError::Proxy => ErrorCode::OAuthProxy,
        OAuthError::Tls => ErrorCode::OAuthTls,
        OAuthError::RateLimited => ErrorCode::OAuthRateLimited,
        OAuthError::ServerUnavailable => ErrorCode::OAuthServerUnavailable,
        OAuthError::Timeout => ErrorCode::OAuthTimeout,
        OAuthError::AuthorizationDenied => ErrorCode::OAuthAuthorizationDenied,
        OAuthError::ExpiredSession => ErrorCode::OAuthSessionExpired,
        OAuthError::ReauthenticationRequired => ErrorCode::OAuthReauthorizationRequired,
        OAuthError::InvalidResponse | OAuthError::InvalidCallback => {
            ErrorCode::OAuthInvalidResponse
        }
        OAuthError::MailboxRefused => ErrorCode::OAuthMailboxRefused,
        OAuthError::MailboxNetwork => ErrorCode::OAuthMailboxNetwork,
        OAuthError::MailboxProxy => ErrorCode::OAuthMailboxProxy,
        OAuthError::MailboxTls => ErrorCode::OAuthMailboxTls,
        OAuthError::MailboxTimeout => ErrorCode::OAuthMailboxTimeout,
        OAuthError::UsePersonalEntry => ErrorCode::OAuthUsePersonalEntry,
        OAuthError::UseOrganizationEntry => ErrorCode::OAuthUseOrganizationEntry,
        OAuthError::Random => ErrorCode::Internal,
    })
}

/// Classifies raw echoed scopes into a standard explicitly-requestable Graph profile.
/// Rejects `Mail.ReadBasic` (cannot fetch `/$value` MIME) and `.Shared`-only scopes
/// so subsequent explicit-scope refreshes never fail and wipe the refresh token.
pub(crate) fn classify_graph_scopes_for_cloud(
    raw_scopes: &[String],
    cloud: MicrosoftCloud,
) -> Option<MicrosoftTokenScopeProfile> {
    let expected_prefix = match cloud {
        MicrosoftCloud::Global => "https://graph.microsoft.com/",
        MicrosoftCloud::China21Vianet => "https://microsoftgraph.chinacloudapi.cn/",
    };
    let mut has_read_write = false;
    let mut has_read = false;
    let mut has_send = false;
    for raw in raw_scopes {
        let lower = raw.trim().to_ascii_lowercase();
        let name = if let Some(rest) = lower.strip_prefix(expected_prefix) {
            rest
        } else if !lower.contains("://") {
            lower.as_str()
        } else {
            continue;
        };
        match name {
            "mail.readwrite" => has_read_write = true,
            "mail.read" => has_read = true,
            "mail.send" => has_send = true,
            _ => {}
        }
    }
    match (has_read_write, has_read, has_send) {
        (true, _, true) => Some(MicrosoftTokenScopeProfile::GraphReadWriteSend),
        (true, _, false) => Some(MicrosoftTokenScopeProfile::GraphReadWrite),
        (false, true, true) => Some(MicrosoftTokenScopeProfile::GraphReadSend),
        (false, true, false) => Some(MicrosoftTokenScopeProfile::GraphReadOnly),
        (false, false, _) => None,
    }
}

/// Classifies raw echoed scopes into an Exchange Online IMAP/SMTP profile.
pub(crate) fn classify_imap_scopes_for_cloud(
    raw_scopes: &[String],
    cloud: MicrosoftCloud,
) -> Option<MicrosoftTokenScopeProfile> {
    let mut has_imap = false;
    let mut has_smtp = false;
    for raw in raw_scopes {
        let lower = raw.trim().to_ascii_lowercase();
        let name = match cloud {
            MicrosoftCloud::Global => {
                if let Some(rest) = lower.strip_prefix("https://outlook.office.com/") {
                    rest
                } else if let Some(rest) = lower.strip_prefix("https://outlook.office365.com/") {
                    rest
                } else if !lower.contains("://") {
                    lower.as_str()
                } else {
                    continue;
                }
            }
            MicrosoftCloud::China21Vianet => {
                if let Some(rest) = lower.strip_prefix("https://partner.outlook.cn/") {
                    rest
                } else if !lower.contains("://") {
                    lower.as_str()
                } else {
                    continue;
                }
            }
        };
        match name {
            "imap.accessasuser.all" => has_imap = true,
            "smtp.send" => has_smtp = true,
            _ => {}
        }
    }
    match (has_imap, has_smtp) {
        (true, true) => Some(MicrosoftTokenScopeProfile::ImapSmtp),
        (true, false) => Some(MicrosoftTokenScopeProfile::ImapOnly),
        (false, _) => None,
    }
}

fn build_refresh_form(
    client_id: &str,
    refresh_token: &SecretValue,
    client_secret: Option<&SecretValue>,
    scope: Option<&str>,
) -> String {
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    if let Some(scope) = scope {
        form.append_pair("scope", scope);
    }
    if let Some(secret) = client_secret {
        form.append_pair("client_secret", secret.expose_secret());
    }
    form.extend_pairs([
        ("grant_type", "refresh_token"),
        ("client_id", client_id),
        ("refresh_token", refresh_token.expose_secret()),
    ])
    .finish()
}

struct ProbeBudget {
    used: usize,
}

impl ProbeBudget {
    fn new() -> Self {
        Self { used: 0 }
    }

    fn consume(&mut self) -> Result<(), AppError> {
        if self.used >= MAX_TOKEN_PROBE_REQUESTS {
            return Err(AppError::new(ErrorCode::OAuthInvalidResponse));
        }
        self.used += 1;
        Ok(())
    }
}

struct ProbeCandidate {
    authority: String,
    profile: MicrosoftTokenScopeProfile,
    id_token: Option<SecretValue>,
}

enum ProbeStepOutcome {
    Matched(ProbeCandidate),
    NoMailScope,
    NextAuthority {
        prefer_consumers: bool,
        prefer_email_domain: bool,
    },
    Fatal(AppError),
}

struct ProbeContext<'a> {
    endpoints: &'a TokenImportEndpoints,
    route: &'a NetRoute,
    client_id: &'a str,
    client_secret: Option<&'a SecretValue>,
    tenant_pinned: bool,
}

async fn run_single_probe(
    ctx: &ProbeContext<'_>,
    endpoint: &Url,
    latest_refresh: &mut SecretValue,
    scope: Option<&str>,
    budget: &mut ProbeBudget,
) -> Result<ProbeExchangeResponse, ProbeStepOutcome> {
    budget.consume().map_err(ProbeStepOutcome::Fatal)?;
    let body = build_refresh_form(ctx.client_id, latest_refresh, ctx.client_secret, scope);
    match refresh_probe(ctx.route, endpoint, body).await {
        Ok(response) => {
            if let Some(rotated) = &response.refresh_token {
                *latest_refresh = rotated.clone();
            }
            Ok(response)
        }
        Err(ProbeEndpointError::Transport(err)) => {
            Err(ProbeStepOutcome::Fatal(oauth_to_app_error(err)))
        }
        Err(ProbeEndpointError::OAuthRejected {
            error,
            error_codes,
            suberror,
        }) => {
            let action = classify_aadsts(&error, &error_codes, suberror.as_deref());
            match action {
                AadstsAction::NextScopeOrProtocol => Err(ProbeStepOutcome::NoMailScope),
                AadstsAction::NextAuthority {
                    prefer_consumers,
                    prefer_email_domain,
                } if !ctx.tenant_pinned => Err(ProbeStepOutcome::NextAuthority {
                    prefer_consumers,
                    prefer_email_domain,
                }),
                other => Err(ProbeStepOutcome::Fatal(action_to_app_error(
                    other,
                    ctx.tenant_pinned,
                ))),
            }
        }
    }
}

async fn probe_graph_on_authority(
    ctx: &ProbeContext<'_>,
    authority: &str,
    latest_refresh: &mut SecretValue,
    budget: &mut ProbeBudget,
) -> ProbeStepOutcome {
    let Ok(token_url) = ctx.endpoints.token_url(authority) else {
        return ProbeStepOutcome::Fatal(AppError::new(ErrorCode::Unsupported));
    };
    let default_scope = match ctx.endpoints.cloud {
        MicrosoftCloud::Global => GRAPH_DEFAULT_SCOPE,
        MicrosoftCloud::China21Vianet => CHINA_GRAPH_DEFAULT_SCOPE,
    };
    let mut saw_no_mail_scope = false;
    for scope in [Some(default_scope), None] {
        match run_single_probe(ctx, &token_url, latest_refresh, scope, budget).await {
            Ok(resp) => {
                if let Some(profile) =
                    classify_graph_scopes_for_cloud(&resp.raw_scopes, ctx.endpoints.cloud)
                {
                    return ProbeStepOutcome::Matched(ProbeCandidate {
                        authority: authority.to_owned(),
                        profile,
                        id_token: resp.id_token,
                    });
                }
                saw_no_mail_scope = true;
                // If `.default` returned HTTP 200 with non-mail Graph scopes (e.g. only `User.Read`),
                // omitting `scope` cannot grant more Graph mail scopes.
                if scope.is_some() {
                    break;
                }
            }
            Err(ProbeStepOutcome::NoMailScope) => {
                saw_no_mail_scope = true;
                continue;
            }
            Err(other) => return other,
        }
    }
    if saw_no_mail_scope {
        ProbeStepOutcome::NoMailScope
    } else {
        ProbeStepOutcome::Fatal(AppError::new(ErrorCode::OAuthMailboxRefused))
    }
}

async fn probe_imap_on_authority(
    ctx: &ProbeContext<'_>,
    authority: &str,
    latest_refresh: &mut SecretValue,
    budget: &mut ProbeBudget,
) -> ProbeStepOutcome {
    let Ok(token_url) = ctx.endpoints.token_url(authority) else {
        return ProbeStepOutcome::Fatal(AppError::new(ErrorCode::Unsupported));
    };
    let (default_scope, imap_scope, smtp_scope) = match ctx.endpoints.cloud {
        MicrosoftCloud::Global => (
            OUTLOOK_DEFAULT_SCOPE,
            OUTLOOK_IMAP_SCOPE,
            OUTLOOK_SMTP_SCOPE,
        ),
        MicrosoftCloud::China21Vianet => (
            CHINA_OUTLOOK_DEFAULT_SCOPE,
            CHINA_OUTLOOK_IMAP_SCOPE,
            CHINA_OUTLOOK_SMTP_SCOPE,
        ),
    };
    let imap_smtp_scope = format!("offline_access {imap_scope} {smtp_scope}");
    let imap_only_scope = format!("offline_access {imap_scope}");
    let scopes: [Option<&str>; 3] = [
        Some(default_scope),
        Some(&imap_smtp_scope),
        Some(&imap_only_scope),
    ];
    for scope in scopes {
        match run_single_probe(ctx, &token_url, latest_refresh, scope, budget).await {
            Ok(resp) => {
                if let Some(profile) =
                    classify_imap_scopes_for_cloud(&resp.raw_scopes, ctx.endpoints.cloud)
                {
                    return ProbeStepOutcome::Matched(ProbeCandidate {
                        authority: authority.to_owned(),
                        profile,
                        id_token: resp.id_token,
                    });
                }
                // If `.default` returned 200 without IMAP scope, try explicit IMAP scopes once.
            }
            Err(ProbeStepOutcome::NoMailScope) => continue,
            Err(other) => return other,
        }
    }
    ProbeStepOutcome::NoMailScope
}

struct ParsedIdInfo {
    tid: String,
    issuer: String,
    address_hint: Option<String>,
}

fn validate_optional_id_token(
    id_token: Option<&SecretValue>,
    client_id: &str,
    cloud: MicrosoftCloud,
) -> Result<Option<ParsedIdInfo>, OAuthError> {
    let Some(token) = id_token else {
        return Ok(None);
    };
    let claims = parse_id_token(token, client_id, None)?;
    let tenant = claims.string("tid").ok_or(OAuthError::InvalidResponse)?;
    let object = claims.string("oid").ok_or(OAuthError::InvalidResponse)?;
    if !is_guid(tenant)
        || !is_guid(object)
        || claims.issuer != expected_issuer_for_cloud(cloud, tenant)
    {
        return Err(OAuthError::InvalidResponse);
    }
    if cloud == MicrosoftCloud::China21Vianet && tenant.eq_ignore_ascii_case(CONSUMER_TENANT) {
        return Err(OAuthError::InvalidResponse);
    }
    let hint = clean_mailbox_candidate(claims.string("email"))
        .or_else(|| clean_mailbox_candidate(claims.string("preferred_username")));
    Ok(Some(ParsedIdInfo {
        tid: tenant.to_ascii_lowercase(),
        issuer: claims.issuer,
        address_hint: hint,
    }))
}

fn is_safe_mailbox_path_segment(mailbox: &str) -> bool {
    address_shaped(mailbox).is_some()
        && !mailbox.chars().any(|c| matches!(c, '/' | '?' | '#' | '%'))
}

async fn prove_graph_mailbox_and_subject(
    graph_base_url: &Url,
    route: &NetRoute,
    access_token: &SecretValue,
    mailbox: &str,
    id_info: Option<&ParsedIdInfo>,
) -> Result<String, OAuthError> {
    // 1. Mandatory inbox probe: proves Mail.Read/Mail.ReadWrite access and
    // produces the immutable Graph inbox folder ID used as deterministic subject.
    let inbox_url = graph_endpoint_url(graph_base_url, "/me/mailFolders/inbox?$select=id")?;
    let inbox_resp = graph_get_with_retry(route, &inbox_url, access_token).await?;
    let inbox_id = match inbox_resp.status {
        200 => {
            let parsed: GraphFolderIdResponse = serde_json::from_slice(&inbox_resp.body)
                .map_err(|_| OAuthError::InvalidResponse)?;
            parsed
                .id
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
                .ok_or(OAuthError::InvalidResponse)?
        }
        401 | 403 | 404 => return Err(OAuthError::MailboxRefused),
        429 => return Err(OAuthError::RateLimited),
        500..=599 => return Err(OAuthError::ServerUnavailable),
        _ => return Err(OAuthError::InvalidResponse),
    };

    // 2. Reject-on-mismatch ownership checks via `/me`, `/users/{mailbox}`, and `id_token`.
    let me_url = graph_endpoint_url(
        graph_base_url,
        "/me?$select=mail,userPrincipalName,otherMails",
    )?;
    let me_resp = graph_get_with_retry(route, &me_url, access_token).await?;
    match me_resp.status {
        200 => {
            if let Ok(profile) = serde_json::from_slice::<GraphMeResponse>(&me_resp.body) {
                let mut candidates = Vec::new();
                if let Some(addr) = clean_mailbox_candidate(profile.mail.as_deref()) {
                    candidates.push(addr);
                }
                for other in &profile.other_mails {
                    if let Some(addr) = clean_mailbox_candidate(Some(other.as_str())) {
                        candidates.push(addr);
                    }
                }
                if let Some(addr) = clean_mailbox_candidate(profile.user_principal_name.as_deref())
                {
                    candidates.push(addr);
                }
                if !candidates.is_empty()
                    && !candidates
                        .iter()
                        .any(|candidate| candidate.eq_ignore_ascii_case(mailbox))
                {
                    return Err(OAuthError::MailboxRefused);
                }
            }
        }
        401 | 403 => {
            // Missing `User.Read`: try `/users/{mailbox}/mailFolders/inbox?$select=id`
            // as an extra mismatch guard when the address has safe path characters.
            let mut confirmed_by_users_endpoint = false;
            if is_safe_mailbox_path_segment(mailbox) {
                let encoded = crate::graph::encode_path_segment(mailbox);
                let user_inbox_url = graph_endpoint_url(
                    graph_base_url,
                    &format!("/users/{encoded}/mailFolders/inbox?$select=id"),
                )?;
                let user_resp = graph_get_with_retry(route, &user_inbox_url, access_token).await?;
                match user_resp.status {
                    200 => {
                        let parsed: GraphFolderIdResponse = serde_json::from_slice(&user_resp.body)
                            .map_err(|_| OAuthError::InvalidResponse)?;
                        let other_id = parsed
                            .id
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .ok_or(OAuthError::InvalidResponse)?;
                        if other_id != inbox_id {
                            return Err(OAuthError::MailboxRefused);
                        }
                        confirmed_by_users_endpoint = true;
                    }
                    429 => return Err(OAuthError::RateLimited),
                    500..=599 => return Err(OAuthError::ServerUnavailable),
                    _ => {}
                }
            }
            if !confirmed_by_users_endpoint
                && let Some(hint) = id_info.and_then(|info| info.address_hint.as_deref())
                && !hint.eq_ignore_ascii_case(mailbox)
            {
                return Err(OAuthError::MailboxRefused);
            }
        }
        429 => return Err(OAuthError::RateLimited),
        500..=599 => return Err(OAuthError::ServerUnavailable),
        _ => {}
    }

    Ok(format!("graph-inbox:{inbox_id}"))
}

fn email_domain_authority(mailbox: &str) -> Option<String> {
    let domain = mailbox.split('@').nth(1)?.trim().to_ascii_lowercase();
    is_valid_tenant_domain(&domain).then_some(domain)
}

pub(crate) async fn verify_imported_token(
    params: VerifyMicrosoftTokenParams<'_>,
) -> Result<VerifiedImportedToken, AppError> {
    let endpoints = TokenImportEndpoints::for_cloud(params.cloud);
    verify_imported_token_with_endpoints(params, &endpoints).await
}

pub(crate) async fn verify_imported_token_with_endpoints(
    params: VerifyMicrosoftTokenParams<'_>,
    endpoints: &TokenImportEndpoints,
) -> Result<VerifiedImportedToken, AppError> {
    if !is_microsoft_provider_id(params.provider_id) {
        return Err(AppError::new(ErrorCode::Unsupported));
    }
    if params.cloud != endpoints.cloud {
        return Err(AppError::new(ErrorCode::Internal));
    }
    if params.cloud == MicrosoftCloud::China21Vianet && params.provider_id != WORK_PROVIDER_ID {
        return Err(AppError::validation("cloud"));
    }
    let mailbox =
        address_shaped(params.email_address).ok_or_else(|| AppError::validation("emailAddress"))?;
    let client_id =
        validate_client_id(params.client_id).map_err(|_| AppError::validation("clientId"))?;
    let mut latest_refresh = validate_refresh_token(params.refresh_token)
        .map_err(|_| AppError::validation("refreshToken"))?;
    let client_secret = validate_optional_client_secret(params.client_secret)
        .map_err(|_| AppError::validation("clientSecret"))?;
    let pinned_authority = match params.tenant.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(
            validate_authority_for_cloud(raw, params.cloud)
                .map_err(|_| AppError::validation("tenant"))?,
        ),
        None => None,
    };

    tokio::time::timeout(VERIFY_OVERALL_TIMEOUT, async {
        verify_imported_token_inner(
            &params,
            endpoints,
            &mailbox,
            &client_id,
            &mut latest_refresh,
            client_secret,
            pinned_authority,
        )
        .await
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::OAuthTimeout))?
}

async fn verify_imported_token_inner(
    params: &VerifyMicrosoftTokenParams<'_>,
    endpoints: &TokenImportEndpoints,
    mailbox: &str,
    client_id: &str,
    latest_refresh: &mut SecretValue,
    client_secret: Option<SecretValue>,
    pinned_authority: Option<String>,
) -> Result<VerifiedImportedToken, AppError> {
    let tenant_pinned = pinned_authority.is_some();
    let preferred_unpinned = if tenant_pinned {
        None
    } else {
        params
            .preferred_authority
            .and_then(|raw| validate_authority_for_cloud(raw, params.cloud).ok())
    };
    let default_authority = if params.cloud == MicrosoftCloud::China21Vianet {
        "organizations".to_owned()
    } else if params.provider_id == PERSONAL_PROVIDER_ID {
        "consumers".to_owned()
    } else {
        "organizations".to_owned()
    };
    let initial_authority = pinned_authority
        .clone()
        .or(preferred_unpinned)
        .unwrap_or_else(|| default_authority.clone());
    let email_domain = email_domain_authority(mailbox);

    let mut authorities_to_try = if !tenant_pinned && initial_authority != default_authority {
        // Try the previously-verified custom tenant first, keeping the standard
        // authority ready as an unpinned fallback if the user rotated apps.
        vec![default_authority, initial_authority]
    } else {
        vec![initial_authority]
    };
    let mut tried_authorities: Vec<String> = Vec::new();
    let mut budget = ProbeBudget::new();
    let mut chosen: Option<ProbeCandidate> = None;
    let mut last_error: Option<AppError> = None;

    let probe_ctx = ProbeContext {
        endpoints,
        route: params.route,
        client_id,
        client_secret: client_secret.as_ref(),
        tenant_pinned,
    };

    while let Some(authority) = authorities_to_try.pop() {
        if tried_authorities.contains(&authority) {
            continue;
        }
        tried_authorities.push(authority.clone());

        let mut push_fallback = |prefer_consumers: bool, prefer_email_domain: bool| {
            if tenant_pinned {
                return;
            }
            if params.cloud == MicrosoftCloud::China21Vianet {
                // 21Vianet hosts organizational tenants only: never probe `/consumers` or `/common`.
                if prefer_email_domain
                    && let Some(domain) = &email_domain
                    && !tried_authorities.contains(domain)
                    && !authorities_to_try.contains(domain)
                {
                    authorities_to_try.push(domain.clone());
                }
                return;
            }
            let mut next = Vec::new();
            if prefer_consumers {
                next.push("consumers".to_owned());
            }
            if prefer_email_domain && let Some(domain) = &email_domain {
                next.push(domain.clone());
            }
            next.push("common".to_owned());
            if !prefer_consumers && params.provider_id == WORK_PROVIDER_ID {
                next.push("consumers".to_owned());
            }
            for candidate in next.into_iter().rev() {
                if !tried_authorities.contains(&candidate)
                    && !authorities_to_try.contains(&candidate)
                {
                    authorities_to_try.push(candidate);
                }
            }
        };

        match params.protocol {
            OAuthTokenProtocolPreference::Graph => {
                match probe_graph_on_authority(&probe_ctx, &authority, latest_refresh, &mut budget)
                    .await
                {
                    ProbeStepOutcome::Matched(candidate) => {
                        chosen = Some(candidate);
                        break;
                    }
                    ProbeStepOutcome::NoMailScope => {
                        last_error = Some(AppError::new(ErrorCode::OAuthMailboxRefused));
                        break;
                    }
                    ProbeStepOutcome::NextAuthority {
                        prefer_consumers,
                        prefer_email_domain,
                    } => {
                        last_error = Some(AppError::validation("clientId"));
                        push_fallback(prefer_consumers, prefer_email_domain);
                    }
                    ProbeStepOutcome::Fatal(err) => return Err(err),
                }
            }
            OAuthTokenProtocolPreference::ImapSmtp => {
                match probe_imap_on_authority(&probe_ctx, &authority, latest_refresh, &mut budget)
                    .await
                {
                    ProbeStepOutcome::Matched(candidate) => {
                        chosen = Some(candidate);
                        break;
                    }
                    ProbeStepOutcome::NoMailScope => {
                        last_error = Some(AppError::new(ErrorCode::OAuthMailboxRefused));
                        break;
                    }
                    ProbeStepOutcome::NextAuthority {
                        prefer_consumers,
                        prefer_email_domain,
                    } => {
                        last_error = Some(AppError::validation("clientId"));
                        push_fallback(prefer_consumers, prefer_email_domain);
                    }
                    ProbeStepOutcome::Fatal(err) => return Err(err),
                }
            }
            OAuthTokenProtocolPreference::Auto => {
                let graph_candidate = match probe_graph_on_authority(
                    &probe_ctx,
                    &authority,
                    latest_refresh,
                    &mut budget,
                )
                .await
                {
                    ProbeStepOutcome::Matched(candidate) => Some(candidate),
                    ProbeStepOutcome::NoMailScope => None,
                    ProbeStepOutcome::NextAuthority {
                        prefer_consumers,
                        prefer_email_domain,
                    } => {
                        last_error = Some(AppError::validation("clientId"));
                        push_fallback(prefer_consumers, prefer_email_domain);
                        continue;
                    }
                    ProbeStepOutcome::Fatal(err) => return Err(err),
                };

                // If Graph already has full read/write/send capability (rank 4),
                // prefer Graph immediately without spending another probe on IMAP.
                if let Some(ref gc) = graph_candidate
                    && gc.profile.rank() >= 4
                {
                    chosen = graph_candidate;
                    break;
                }

                // Otherwise probe IMAP as well to handle IMAP-only tokens (e.g.
                // Thunderbird) or dual-resource tokens where IMAP has fuller permissions.
                let imap_candidate = match probe_imap_on_authority(
                    &probe_ctx,
                    &authority,
                    latest_refresh,
                    &mut budget,
                )
                .await
                {
                    ProbeStepOutcome::Matched(candidate) => Some(candidate),
                    ProbeStepOutcome::NoMailScope => None,
                    ProbeStepOutcome::NextAuthority {
                        prefer_consumers,
                        prefer_email_domain,
                    } => {
                        if graph_candidate.is_some() {
                            None
                        } else {
                            last_error = Some(AppError::validation("clientId"));
                            push_fallback(prefer_consumers, prefer_email_domain);
                            continue;
                        }
                    }
                    ProbeStepOutcome::Fatal(err) => {
                        if graph_candidate.is_some() {
                            None
                        } else {
                            return Err(err);
                        }
                    }
                };

                chosen = match (graph_candidate, imap_candidate) {
                    (Some(g), Some(i)) => {
                        if i.profile.rank() > g.profile.rank() {
                            Some(i)
                        } else {
                            Some(g)
                        }
                    }
                    (Some(g), None) => Some(g),
                    (None, Some(i)) => Some(i),
                    (None, None) => {
                        last_error = Some(AppError::new(ErrorCode::OAuthMailboxRefused));
                        None
                    }
                };
                if chosen.is_some() {
                    break;
                }
            }
        }
    }

    let candidate = chosen.ok_or_else(|| {
        last_error.unwrap_or_else(|| AppError::new(ErrorCode::OAuthMailboxRefused))
    })?;

    let probe_id_info =
        validate_optional_id_token(candidate.id_token.as_ref(), client_id, params.cloud)
            .map_err(oauth_to_app_error)?;

    // Determine effective provider_id (auto-adapting personal vs work on new
    // global account imports while keeping existing provider_id locked on reauth
    // and locking China 21Vianet to `microsoft-work`).
    let effective_provider_id = if params.cloud == MicrosoftCloud::China21Vianet {
        WORK_PROVIDER_ID
    } else if params.allow_provider_adaptation {
        if let Some(ref info) = probe_id_info {
            if info.tid.eq_ignore_ascii_case(CONSUMER_TENANT) {
                PERSONAL_PROVIDER_ID
            } else {
                WORK_PROVIDER_ID
            }
        } else if candidate.authority == "consumers" {
            PERSONAL_PROVIDER_ID
        } else if candidate.authority == "organizations" {
            WORK_PROVIDER_ID
        } else {
            params.provider_id
        }
    } else {
        params.provider_id
    };

    let requires_client_secret = client_secret.is_some();
    let registration = custom_token_registration_with_endpoints(
        effective_provider_id,
        candidate.profile,
        requires_client_secret,
        &candidate.authority,
        client_id,
        endpoints,
    )
    .map_err(oauth_to_app_error)?;

    // Final canonical refresh with EXACT `registration.scopes` through the
    // standard `exchange` + `granted_scopes` path. Guarantees that subsequent
    // runtime `TokenManager::refresh_owned` calls will succeed and never wipe
    // the stored refresh token due to an ungrantable synthesized scope.
    let (tokens, final_id_token) = exchange_refresh_for_registration(
        params.route,
        &registration,
        latest_refresh,
        client_secret,
    )
    .await
    .map_err(oauth_to_app_error)?;

    let final_id_info = match final_id_token.as_ref() {
        Some(token) => validate_optional_id_token(Some(token), client_id, params.cloud)
            .map_err(oauth_to_app_error)?
            .or(probe_id_info),
        None => probe_id_info,
    };

    let subject = match candidate.profile.protocol() {
        ResolvedOAuthMailProtocol::Graph => prove_graph_mailbox_and_subject(
            &endpoints.graph_base_url,
            params.route,
            &tokens.access_token,
            mailbox,
            final_id_info.as_ref(),
        )
        .await
        .map_err(oauth_to_app_error)?,
        ResolvedOAuthMailProtocol::ImapSmtp => {
            crate::imap::prove_mailbox_access(
                params.route,
                &endpoints.imap_host,
                endpoints.imap_port,
                endpoints.imap_tls,
                mailbox,
                &tokens.access_token,
            )
            .await
            .map_err(OAuthError::into_mailbox_proof_error)
            .map_err(oauth_to_app_error)?;
            format!("imap-mailbox:{}", mailbox.trim().to_ascii_lowercase())
        }
    };

    let issuer = final_id_info
        .map(|info| info.issuer)
        .unwrap_or_else(|| expected_issuer_for_cloud(params.cloud, &candidate.authority));

    let authorization = VerifiedAuthorization {
        binding: GrantBinding {
            provider_id: registration.id.clone(),
            issuer,
            client_registration_id: registration.registration_id.clone(),
            client_id: registration.client_id.clone(),
            subject,
            mailbox: mailbox.to_owned(),
            grant_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            resource: registration.resource.clone(),
            scopes: registration.scopes.clone(),
        },
        tokens: TokenSet {
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_at: tokens.expires_at,
            target: Some(registration.default_target()),
            scopes: tokens.scopes,
            client_secret: tokens.client_secret,
        },
    };

    Ok(VerifiedImportedToken {
        registration,
        authorization,
        protocol: candidate.profile.protocol(),
        can_write: candidate.profile.can_write(),
        can_send: candidate.profile.can_send(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    const CLIENT_A: &str = "11111111-2222-3333-4444-555555555555";
    const TENANT_GUID: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

    #[test]
    fn token_registration_id_round_trips_all_profiles_and_rejects_tamper() {
        let profiles = [
            MicrosoftTokenScopeProfile::GraphReadWriteSend,
            MicrosoftTokenScopeProfile::GraphReadSend,
            MicrosoftTokenScopeProfile::GraphReadWrite,
            MicrosoftTokenScopeProfile::GraphReadOnly,
            MicrosoftTokenScopeProfile::ImapSmtp,
            MicrosoftTokenScopeProfile::ImapOnly,
        ];
        let authorities = [
            "consumers",
            "organizations",
            "common",
            TENANT_GUID,
            "contoso.com",
        ];
        for provider in [PERSONAL_PROVIDER_ID, WORK_PROVIDER_ID] {
            for profile in profiles {
                for requires_secret in [false, true] {
                    for authority in authorities {
                        let reg = custom_token_registration(
                            provider,
                            profile,
                            requires_secret,
                            authority,
                            CLIENT_A,
                        )
                        .expect("registration should construct");
                        let reconstructed = reconstruct_token_registration(
                            provider,
                            &reg.registration_id,
                            &CLIENT_A.to_ascii_uppercase(),
                        )
                        .expect("registration should reconstruct deterministically");
                        assert_eq!(reconstructed.id, reg.id);
                        assert_eq!(reconstructed.registration_id, reg.registration_id);
                        assert_eq!(reconstructed.client_id, CLIENT_A);
                        assert_eq!(reconstructed.scopes, profile.scopes());
                        assert_eq!(reconstructed.requires_client_secret, requires_secret);
                        let caps = grant_capabilities_for_token(provider, &reg.registration_id)
                            .expect("capabilities should resolve");
                        assert_eq!(
                            caps.reauthorization,
                            OAuthReauthorizationMode::ImportedToken
                        );
                        assert_eq!(caps.can_send, profile.can_send());
                        assert_eq!(caps.can_write, profile.can_write());

                        // Tampering with hash or client_id is rejected.
                        assert!(
                            reconstruct_token_registration(
                                provider,
                                &reg.registration_id,
                                "99999999-2222-3333-4444-555555555555",
                            )
                            .is_err()
                        );
                        let wrong_provider = if provider == PERSONAL_PROVIDER_ID {
                            WORK_PROVIDER_ID
                        } else {
                            PERSONAL_PROVIDER_ID
                        };
                        assert!(
                            reconstruct_token_registration(
                                wrong_provider,
                                &reg.registration_id,
                                CLIENT_A,
                            )
                            .is_err()
                        );
                    }
                }
            }
        }

        // Authority path/delimiter injection is rejected.
        for bad in [
            "common/evil",
            "contoso.com?x=1",
            "contoso.com#frag",
            "a:b",
            "localhost",
            "127.0.0.1",
            "",
        ] {
            assert!(
                validate_authority(bad).is_err(),
                "expected reject for {bad}"
            );
        }
    }

    #[test]
    fn aadsts_classification_matrix_covers_fallback_abort_and_field_errors() {
        // 65001 / 70000 / 70011 -> NextScopeOrProtocol (even with invalid_grant + consent_required suberror).
        assert_eq!(
            classify_aadsts("invalid_grant", &[65001], Some("consent_required")),
            AadstsAction::NextScopeOrProtocol
        );
        assert_eq!(
            classify_aadsts("invalid_scope", &[70011], None),
            AadstsAction::NextScopeOrProtocol
        );

        // Expired / revoked -> immediate ExpiredToken abort.
        for code in [70008, 700082, 50173, 700084] {
            assert_eq!(
                classify_aadsts("invalid_grant", &[code], None),
                AadstsAction::ExpiredToken,
                "code {code}"
            );
        }

        // Single-tenant org app -> email domain fallback.
        assert_eq!(
            classify_aadsts("unauthorized_client", &[50194], None),
            AadstsAction::NextAuthority {
                prefer_consumers: false,
                prefer_email_domain: true,
            }
        );

        // Personal-only app hitting /common -> /consumers fallback.
        assert_eq!(
            classify_aadsts("invalid_request", &[9002331], None),
            AadstsAction::NextAuthority {
                prefer_consumers: true,
                prefer_email_domain: false,
            }
        );

        // Confidential client secret errors -> validation("clientSecret").
        for code in [7000218, 7000215, 7000222] {
            let action = classify_aadsts("invalid_client", &[code], None);
            assert_eq!(action, AadstsAction::ClientSecretError);
            let err = action_to_app_error(action, false);
            assert_eq!(err.code, ErrorCode::Validation);
            assert_eq!(err.field.as_deref(), Some("clientSecret"));
        }

        // SPA client -> validation("clientId").
        let spa = action_to_app_error(classify_aadsts("invalid_client", &[9002327], None), false);
        assert_eq!(spa.code, ErrorCode::Validation);
        assert_eq!(spa.field.as_deref(), Some("clientId"));

        // Sovereign / unsupported cloud -> Unsupported.
        let cloud = action_to_app_error(classify_aadsts("invalid_grant", &[90072], None), false);
        assert_eq!(cloud.code, ErrorCode::Unsupported);
    }

    async fn spawn_http_mock<F>(handler: F) -> (u16, tokio::task::JoinHandle<()>)
    where
        F: Fn(&str, &str, &str, &str) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handler = Arc::new(handler);
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut reader = BufReader::new(stream);
                    let mut request_line = String::new();
                    if reader.read_line(&mut request_line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let mut parts = request_line.split_whitespace();
                    let method = parts.next().unwrap_or("").to_owned();
                    let path = parts.next().unwrap_or("").to_owned();
                    let mut content_len = 0usize;
                    let mut auth = String::new();
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                        if let Some(v) = line
                            .strip_prefix("authorization:")
                            .or_else(|| line.strip_prefix("Authorization:"))
                        {
                            auth = v.trim().to_owned();
                        }
                    }
                    let mut body = vec![0u8; content_len];
                    if content_len > 0 {
                        let _ = reader.read_exact(&mut body).await;
                    }
                    let body_str = String::from_utf8_lossy(&body).to_string();
                    let (status, resp_body) = handler(&method, &path, &auth, &body_str);
                    let reason = match status {
                        200 => "OK",
                        400 => "Bad Request",
                        403 => "Forbidden",
                        404 => "Not Found",
                        _ => "Error",
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let mut inner = reader.into_inner();
                    let _ = inner.write_all(resp.as_bytes()).await;
                });
            }
        });
        (port, task)
    }

    fn mock_endpoints(http_port: u16, imap_port: u16) -> TokenImportEndpoints {
        mock_endpoints_for_cloud(MicrosoftCloud::Global, http_port, imap_port)
    }

    fn mock_endpoints_for_cloud(
        cloud: MicrosoftCloud,
        http_port: u16,
        imap_port: u16,
    ) -> TokenImportEndpoints {
        TokenImportEndpoints {
            cloud,
            login_base_url: format!("http://127.0.0.1:{http_port}"),
            graph_base_url: Url::parse(&format!("http://127.0.0.1:{http_port}/v1.0")).unwrap(),
            imap_host: "127.0.0.1".into(),
            imap_port,
            imap_tls: TlsMode::Plaintext,
        }
    }

    #[tokio::test]
    async fn verify_imported_token_graph_short_scopes_rotation_readonly_and_mismatch_guards() {
        let seen_requests: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = seen_requests.clone();
        let (port, task) = spawn_http_mock(move |_method, path, _auth, body| {
            seen_clone.lock().unwrap().push((path.to_owned(), body.to_owned()));
            if path.ends_with("/oauth2/v2.0/token") {
                let form: std::collections::HashMap<String, String> =
                    url::form_urlencoded::parse(body.as_bytes())
                        .into_owned()
                        .collect();
                let scope = form.get("scope").cloned().unwrap_or_default();
                let rt = form.get("refresh_token").cloned().unwrap_or_default();

                // Simulate AADSTS50194 on /organizations so single-tenant domain fallback triggers.
                if path.starts_with("/organizations/") && rt == "rt-single-tenant" {
                    return (
                        400,
                        r#"{"error":"unauthorized_client","error_codes":[50194]}"#.to_owned(),
                    );
                }

                // Bare Mail.Read token (no write, no send).
                if rt.starts_with("rt-readonly") {
                    if scope.contains("graph.microsoft.com/.default") {
                        return (
                            200,
                            r#"{"access_token":"at-ro-probe","refresh_token":"rt-readonly-rot1","token_type":"Bearer","expires_in":3600,"scope":"Mail.Read"}"#.to_owned(),
                        );
                    }
                    if scope.contains("outlook.office.com/.default") {
                        return (
                            400,
                            r#"{"error":"invalid_grant","error_codes":[65001]}"#.to_owned(),
                        );
                    }
                    // Final canonical exchange must receive rotated rt-readonly-rot1!
                    assert_eq!(rt, "rt-readonly-rot1");
                    assert!(scope.contains("https://graph.microsoft.com/Mail.Read"));
                    assert!(!scope.contains("Mail.ReadWrite"));
                    return (
                        200,
                        r#"{"access_token":"at-ro-final","refresh_token":"rt-readonly-rot2","token_type":"Bearer","expires_in":3600,"scope":"Mail.Read"}"#.to_owned(),
                    );
                }

                // Full Graph token with short scope echo and refresh rotation.
                if scope.contains("graph.microsoft.com/.default") {
                    return (
                        200,
                        r#"{"access_token":"at-probe","refresh_token":"rt-rotated-1","token_type":"Bearer","expires_in":3600,"scope":"Mail.ReadWrite Mail.Send User.Read"}"#.to_owned(),
                    );
                }
                // Canonical final exchange.
                assert_eq!(rt, "rt-rotated-1");
                assert!(scope.contains("https://graph.microsoft.com/Mail.ReadWrite"));
                assert!(scope.contains("https://graph.microsoft.com/Mail.Send"));
                return (
                    200,
                    r#"{"access_token":"at-final","refresh_token":"rt-rotated-2","token_type":"Bearer","expires_in":3600,"scope":"Mail.ReadWrite Mail.Send"}"#.to_owned(),
                );
            }

            // Graph endpoints
            if path.starts_with("/v1.0/me/mailFolders/inbox") {
                return (200, r#"{"id":"INBOX-ID-1"}"#.to_owned());
            }
            if path.starts_with("/v1.0/me?") {
                if _auth == "Bearer at-ro-final" {
                    return (403, r#"{"error":{"code":"ErrorAccessDenied"}}"#.to_owned());
                }
                return (
                    200,
                    r#"{"mail":"alice@contoso.com","userPrincipalName":"alice@contoso.com"}"#.to_owned(),
                );
            }
            if path.starts_with("/v1.0/users/wrong%40contoso.com/mailFolders/inbox") {
                return (200, r#"{"id":"OTHER-INBOX-999"}"#.to_owned());
            }
            (404, r#"{"error":{"code":"NotFound"}}"#.to_owned())
        })
        .await;

        let endpoints = mock_endpoints(port, 1);

        // 1. Single-tenant org fallback on AADSTS50194 -> /contoso.com, full g-rws, rotated refresh persisted.
        let full = verify_imported_token_with_endpoints(
            VerifyMicrosoftTokenParams {
                cloud: MicrosoftCloud::Global,
                provider_id: WORK_PROVIDER_ID,
                email_address: "alice@contoso.com",
                client_id: CLIENT_A,
                refresh_token: &SecretValue::new("rt-single-tenant".into()),
                client_secret: None,
                protocol: OAuthTokenProtocolPreference::Auto,
                tenant: None,
                preferred_authority: None,
                route: &NetRoute::default(),
                allow_provider_adaptation: true,
            },
            &endpoints,
        )
        .await
        .expect("single-tenant org token should verify");
        assert_eq!(full.protocol, ResolvedOAuthMailProtocol::Graph);
        assert!(full.can_write);
        assert!(full.can_send);
        assert_eq!(full.authorization.binding.subject, "graph-inbox:INBOX-ID-1");
        assert!(
            full.registration
                .registration_id
                .starts_with("ms-token-v1:work:g-rws:pub:contoso.com:")
        );
        assert_eq!(
            full.authorization
                .tokens
                .refresh_token
                .as_ref()
                .unwrap()
                .expose_secret(),
            "rt-rotated-2"
        );

        // 2. Bare Mail.Read-only token where /me returns 403 and no id_token -> g-r succeeds with can_write=false, can_send=false.
        let readonly = verify_imported_token_with_endpoints(
            VerifyMicrosoftTokenParams {
                cloud: MicrosoftCloud::Global,
                provider_id: PERSONAL_PROVIDER_ID,
                email_address: "bob@outlook.com",
                client_id: CLIENT_A,
                refresh_token: &SecretValue::new("rt-readonly".into()),
                client_secret: None,
                protocol: OAuthTokenProtocolPreference::Auto,
                tenant: None,
                preferred_authority: None,
                route: &NetRoute::default(),
                allow_provider_adaptation: true,
            },
            &endpoints,
        )
        .await
        .expect("bare Mail.Read token should verify as g-r");
        assert_eq!(readonly.protocol, ResolvedOAuthMailProtocol::Graph);
        assert!(!readonly.can_write);
        assert!(!readonly.can_send);
        assert_eq!(
            readonly.authorization.binding.subject,
            "graph-inbox:INBOX-ID-1"
        );
        assert_eq!(
            readonly
                .authorization
                .tokens
                .refresh_token
                .as_ref()
                .unwrap()
                .expose_secret(),
            "rt-readonly-rot2"
        );

        // 3. /me mismatch with claimed email -> OAuthMailboxRefused.
        let mismatch = verify_imported_token_with_endpoints(
            VerifyMicrosoftTokenParams {
                cloud: MicrosoftCloud::Global,
                provider_id: WORK_PROVIDER_ID,
                email_address: "wrong@contoso.com",
                client_id: CLIENT_A,
                refresh_token: &SecretValue::new("rt-single-tenant".into()),
                client_secret: None,
                protocol: OAuthTokenProtocolPreference::Graph,
                tenant: Some("contoso.com"),
                preferred_authority: None,
                route: &NetRoute::default(),
                allow_provider_adaptation: false,
            },
            &endpoints,
        )
        .await
        .err()
        .expect("mismatch should return Err");
        assert_eq!(mismatch.code, ErrorCode::OAuthMailboxRefused);

        // 4. Even when /me returns 403 (at-ro-final), /users/{email}/mailFolders/inbox returning a DIFFERENT inbox ID rejects!
        let users_mismatch = verify_imported_token_with_endpoints(
            VerifyMicrosoftTokenParams {
                cloud: MicrosoftCloud::Global,
                provider_id: WORK_PROVIDER_ID,
                email_address: "wrong@contoso.com",
                client_id: CLIENT_A,
                refresh_token: &SecretValue::new("rt-readonly".into()),
                client_secret: None,
                protocol: OAuthTokenProtocolPreference::Graph,
                tenant: Some("contoso.com"),
                preferred_authority: None,
                route: &NetRoute::default(),
                allow_provider_adaptation: false,
            },
            &endpoints,
        )
        .await
        .err()
        .expect("users inbox mismatch should return Err");
        assert_eq!(users_mismatch.code, ErrorCode::OAuthMailboxRefused);

        task.abort();
    }

    async fn spawn_imap_xoauth2_mock(
        expected_user: &'static str,
        expected_token: &'static str,
    ) -> (u16, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut reader = BufReader::new(stream);
                    let _ = reader
                        .get_mut()
                        .write_all(b"* OK [CAPABILITY IMAP4rev1 AUTH=XOAUTH2] mock\r\n")
                        .await;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                            break;
                        }
                        let trimmed = line.trim();
                        let mut parts = trimmed.splitn(3, ' ');
                        let tag = parts.next().unwrap_or("A0");
                        let cmd = parts.next().unwrap_or("").to_ascii_uppercase();
                        let rest = parts.next().unwrap_or("");
                        match cmd.as_str() {
                            "CAPABILITY" => {
                                let _ = reader
                                    .get_mut()
                                    .write_all(
                                        format!(
                                            "* CAPABILITY IMAP4rev1 AUTH=XOAUTH2\r\n{tag} OK\r\n"
                                        )
                                        .as_bytes(),
                                    )
                                    .await;
                            }
                            "AUTHENTICATE" => {
                                use base64::{Engine, engine::general_purpose::STANDARD};
                                let expected_raw = format!(
                                    "user={expected_user}\x01auth=Bearer {expected_token}\x01\x01"
                                );
                                let expected_b64 = STANDARD.encode(expected_raw);
                                let mut provided = rest
                                    .strip_prefix("XOAUTH2 ")
                                    .map(str::trim)
                                    .unwrap_or("")
                                    .to_owned();
                                if provided.is_empty() {
                                    let _ = reader.get_mut().write_all(b"+ \r\n").await;
                                    let mut cont = String::new();
                                    let _ = reader.read_line(&mut cont).await;
                                    provided = cont.trim().to_owned();
                                }
                                if provided == expected_b64 {
                                    let _ = reader
                                        .get_mut()
                                        .write_all(format!("{tag} OK AUTH\r\n").as_bytes())
                                        .await;
                                } else {
                                    let _ = reader
                                        .get_mut()
                                        .write_all(
                                            format!("{tag} NO AUTHENTICATIONFAILED\r\n").as_bytes(),
                                        )
                                        .await;
                                }
                            }
                            "LOGOUT" => {
                                let _ = reader
                                    .get_mut()
                                    .write_all(format!("* BYE\r\n{tag} OK\r\n").as_bytes())
                                    .await;
                                break;
                            }
                            _ => {
                                let _ = reader
                                    .get_mut()
                                    .write_all(format!("{tag} OK\r\n").as_bytes())
                                    .await;
                            }
                        }
                    }
                });
            }
        });
        (port, task)
    }

    #[tokio::test]
    async fn verify_imported_token_auto_falls_back_from_user_read_graph_to_imap_and_supports_imap_only()
     {
        let (imap_port, imap_task) =
            spawn_imap_xoauth2_mock("lin@outlook.com", "at-imap-final").await;
        let (http_port, http_task) = spawn_http_mock(move |_method, path, _auth, body| {
            if !path.ends_with("/oauth2/v2.0/token") {
                return (404, "{}".to_owned());
            }
            let form: std::collections::HashMap<String, String> =
                url::form_urlencoded::parse(body.as_bytes())
                    .into_owned()
                    .collect();
            let scope = form.get("scope").cloned().unwrap_or_default();
            let rt = form.get("refresh_token").cloned().unwrap_or_default();

            if rt == "rt-imap-only" || rt == "rt-imap-only-rot1" {
                if scope.contains("graph.microsoft.com/.default") || scope.is_empty() {
                    // Unconsented Graph (.default and omitted scope) -> 65001 must fall back to IMAP, NOT abort as expired.
                    return (
                        400,
                        r#"{"error":"invalid_grant","error_codes":[65001],"suberror":"consent_required"}"#.to_owned(),
                    );
                }
                if scope.contains("outlook.office.com/.default") {
                    return (
                        200,
                        r#"{"access_token":"at-imap-probe","refresh_token":"rt-imap-only-rot1","token_type":"Bearer","expires_in":3600,"scope":"IMAP.AccessAsUser.All"}"#.to_owned(),
                    );
                }
                assert_eq!(rt, "rt-imap-only-rot1");
                assert!(scope.contains("https://outlook.office.com/IMAP.AccessAsUser.All"));
                assert!(!scope.contains("SMTP.Send"));
                return (
                    200,
                    r#"{"access_token":"at-imap-final","refresh_token":"rt-imap-only-rot2","token_type":"Bearer","expires_in":3600,"scope":"IMAP.AccessAsUser.All"}"#.to_owned(),
                );
            }

            // Graph returns User.Read ONLY (no Mail.*), while rotating refresh_token to rt-auto-rot1!
            if scope.contains("graph.microsoft.com/.default") {
                return (
                    200,
                    r#"{"access_token":"at-graph-userread","refresh_token":"rt-auto-rot1","token_type":"Bearer","expires_in":3600,"scope":"User.Read"}"#.to_owned(),
                );
            }
            if scope.contains("outlook.office.com/.default") {
                assert_eq!(rt, "rt-auto-rot1");
                return (
                    200,
                    r#"{"access_token":"at-imap-probe","refresh_token":"rt-auto-rot2","token_type":"Bearer","expires_in":3600,"scope":"IMAP.AccessAsUser.All SMTP.Send"}"#.to_owned(),
                );
            }
            assert_eq!(rt, "rt-auto-rot2");
            assert!(scope.contains("https://outlook.office.com/IMAP.AccessAsUser.All"));
            assert!(scope.contains("https://outlook.office.com/SMTP.Send"));
            (
                200,
                r#"{"access_token":"at-imap-final","refresh_token":"rt-auto-rot3","token_type":"Bearer","expires_in":3600,"scope":"IMAP.AccessAsUser.All SMTP.Send"}"#.to_owned(),
            )
        })
        .await;

        let endpoints = mock_endpoints(http_port, imap_port);

        // 1. Auto mode: Graph grants only User.Read (rotates RT) -> falls through to IMAP i-rws with rotated RT.
        let auto_imap = verify_imported_token_with_endpoints(
            VerifyMicrosoftTokenParams {
                cloud: MicrosoftCloud::Global,
                provider_id: PERSONAL_PROVIDER_ID,
                email_address: "lin@outlook.com",
                client_id: CLIENT_A,
                refresh_token: &SecretValue::new("rt-auto".into()),
                client_secret: None,
                protocol: OAuthTokenProtocolPreference::Auto,
                tenant: None,
                preferred_authority: None,
                route: &NetRoute::default(),
                allow_provider_adaptation: true,
            },
            &endpoints,
        )
        .await
        .expect("Auto should fall through from User.Read-only Graph to IMAP i-rws");
        assert_eq!(auto_imap.protocol, ResolvedOAuthMailProtocol::ImapSmtp);
        assert!(auto_imap.can_write);
        assert!(auto_imap.can_send);
        assert_eq!(
            auto_imap.authorization.binding.subject,
            "imap-mailbox:lin@outlook.com"
        );
        assert_eq!(
            auto_imap
                .authorization
                .tokens
                .refresh_token
                .as_ref()
                .unwrap()
                .expose_secret(),
            "rt-auto-rot3"
        );

        // 2. IMAP-only (no SMTP.Send) -> Graph 65001 falls back to IMAP i-r with can_send=false.
        let imap_only = verify_imported_token_with_endpoints(
            VerifyMicrosoftTokenParams {
                cloud: MicrosoftCloud::Global,
                provider_id: PERSONAL_PROVIDER_ID,
                email_address: "lin@outlook.com",
                client_id: CLIENT_A,
                refresh_token: &SecretValue::new("rt-imap-only".into()),
                client_secret: None,
                protocol: OAuthTokenProtocolPreference::Auto,
                tenant: None,
                preferred_authority: None,
                route: &NetRoute::default(),
                allow_provider_adaptation: true,
            },
            &endpoints,
        )
        .await
        .expect("IMAP-only token should verify as i-r");
        assert_eq!(imap_only.protocol, ResolvedOAuthMailProtocol::ImapSmtp);
        assert!(imap_only.can_write);
        assert!(!imap_only.can_send);
        assert!(
            imap_only
                .registration
                .registration_id
                .starts_with("ms-token-v1:personal:i-r:pub:consumers:")
        );

        http_task.abort();
        imap_task.abort();
    }

    #[test]
    fn china_21vianet_token_registration_id_round_trips_and_rejects_personal_or_common() {
        for profile in [
            MicrosoftTokenScopeProfile::GraphReadWriteSend,
            MicrosoftTokenScopeProfile::GraphReadOnly,
            MicrosoftTokenScopeProfile::ImapSmtp,
            MicrosoftTokenScopeProfile::ImapOnly,
        ] {
            let reg = custom_token_registration_for_cloud(
                MicrosoftCloud::China21Vianet,
                WORK_PROVIDER_ID,
                profile,
                false,
                "contoso.partner.onmschina.cn",
                CLIENT_A,
            )
            .unwrap();
            assert!(reg.registration_id.starts_with(&format!(
                "ms-token-cn-v1:work:{}:pub:contoso.partner.onmschina.cn:",
                profile.slug()
            )));
            assert_eq!(
                reg.token_endpoint.as_str(),
                "https://login.partner.microsoftonline.cn/contoso.partner.onmschina.cn/oauth2/v2.0/token"
            );
            match profile.protocol() {
                ResolvedOAuthMailProtocol::Graph => {
                    assert_eq!(
                        reg.graph_base_url().map(Url::as_str),
                        Some("https://microsoftgraph.chinacloudapi.cn/v1.0")
                    );
                    assert!(reg.scopes.iter().all(|s| s == "offline_access"
                        || s.starts_with("https://microsoftgraph.chinacloudapi.cn/")));
                }
                ResolvedOAuthMailProtocol::ImapSmtp => {
                    let (imap, smtp) = reg.mail_connections("lin@contoso.partner.onmschina.cn");
                    assert_eq!(
                        (imap.host.as_str(), imap.port, imap.tls),
                        ("partner.outlook.cn", 993, TlsMode::Implicit)
                    );
                    assert_eq!(
                        (smtp.host.as_str(), smtp.port, smtp.tls),
                        ("smtp.partner.outlook.cn", 587, TlsMode::StartTls)
                    );
                    assert!(
                        reg.scopes.iter().all(|s| s == "offline_access"
                            || s.starts_with("https://partner.outlook.cn/"))
                    );
                }
            }
            let reconstructed =
                reconstruct_token_registration(WORK_PROVIDER_ID, &reg.registration_id, CLIENT_A)
                    .unwrap();
            assert_eq!(reconstructed.registration_id, reg.registration_id);
            assert_eq!(reconstructed.token_endpoint, reg.token_endpoint);
            assert_eq!(reconstructed.scopes, reg.scopes);
        }

        // Personal + China21Vianet and common/consumers authorities are strictly rejected.
        assert!(
            custom_token_registration_for_cloud(
                MicrosoftCloud::China21Vianet,
                PERSONAL_PROVIDER_ID,
                MicrosoftTokenScopeProfile::GraphReadWriteSend,
                false,
                "organizations",
                CLIENT_A,
            )
            .is_err()
        );
        for bad_authority in ["common", "consumers", CONSUMER_TENANT] {
            assert!(
                custom_token_registration_for_cloud(
                    MicrosoftCloud::China21Vianet,
                    WORK_PROVIDER_ID,
                    MicrosoftTokenScopeProfile::GraphReadWriteSend,
                    false,
                    bad_authority,
                    CLIENT_A,
                )
                .is_err(),
                "{bad_authority}"
            );
        }
    }

    #[tokio::test]
    async fn verify_imported_token_china_21vianet_graph_and_imap_loopback_and_issuer_isolation() {
        use crate::auth::id_token::fixture_token;
        use serde_json::json;

        let seen_paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_paths_clone = seen_paths.clone();
        let (imap_port, imap_task) =
            spawn_imap_xoauth2_mock("lin@contoso.partner.onmschina.cn", "at-cn-imap").await;

        let valid_cn_id_token = fixture_token(json!({
            "iss": format!("https://login.partner.microsoftonline.cn/{TENANT_GUID}/v2.0"),
            "sub": "cn-sub",
            "aud": CLIENT_A,
            "exp": 32_000_000_000u64,
            "tid": TENANT_GUID,
            "oid": "bbbbbbbb-cccc-dddd-eeee-ffffffffffff",
            "email": "lin@contoso.partner.onmschina.cn",
        }))
        .expose_secret()
        .to_owned();
        let cross_cloud_global_id_token = fixture_token(json!({
            "iss": format!("https://login.microsoftonline.com/{TENANT_GUID}/v2.0"),
            "sub": "global-sub",
            "aud": CLIENT_A,
            "exp": 32_000_000_000u64,
            "tid": TENANT_GUID,
            "oid": "bbbbbbbb-cccc-dddd-eeee-ffffffffffff",
            "email": "lin@contoso.partner.onmschina.cn",
        }))
        .expose_secret()
        .to_owned();

        let (http_port, http_task) = spawn_http_mock(move |_method, path, _auth, body| {
            seen_paths_clone.lock().unwrap().push(path.to_owned());
            if path.ends_with("/oauth2/v2.0/token") {
                let form: std::collections::HashMap<String, String> =
                    url::form_urlencoded::parse(body.as_bytes())
                        .into_owned()
                        .collect();
                let scope = form.get("scope").cloned().unwrap_or_default();
                let rt = form.get("refresh_token").cloned().unwrap_or_default();

                // Single-tenant 21Vianet app rejects /organizations with AADSTS50194 -> falls back ONLY to email domain.
                if path.starts_with("/organizations/") && rt == "rt-cn-single-tenant" {
                    return (
                        400,
                        r#"{"error":"unauthorized_client","error_codes":[50194]}"#.to_owned(),
                    );
                }

                // Cross-cloud global issuer id_token returned on a China cloud probe must be rejected!
                if rt == "rt-cross-cloud-iss" {
                    return (
                        200,
                        format!(
                            r#"{{"access_token":"at-bad","refresh_token":"rt-cross-cloud-iss","id_token":"{cross_cloud_global_id_token}","token_type":"Bearer","expires_in":3600,"scope":"https://microsoftgraph.chinacloudapi.cn/Mail.ReadWrite https://microsoftgraph.chinacloudapi.cn/Mail.Send"}}"#
                        ),
                    );
                }

                // 21Vianet IMAP token (`partner.outlook.cn` scopes).
                if rt.starts_with("rt-cn-imap") {
                    if scope.contains("microsoftgraph.chinacloudapi.cn/.default") {
                        return (
                            400,
                            r#"{"error":"invalid_grant","error_codes":[65001]}"#.to_owned(),
                        );
                    }
                    assert!(
                        scope.is_empty() || scope.contains("partner.outlook.cn"),
                        "unexpected China IMAP scope request: {scope}"
                    );
                    return (
                        200,
                        r#"{"access_token":"at-cn-imap","refresh_token":"rt-cn-imap-rot","token_type":"Bearer","expires_in":3600,"scope":"https://partner.outlook.cn/IMAP.AccessAsUser.All https://partner.outlook.cn/SMTP.Send"}"#.to_owned(),
                    );
                }

                // 21Vianet Graph token (short echoed scopes normalized against microsoftgraph.chinacloudapi.cn).
                assert!(
                    scope.contains("microsoftgraph.chinacloudapi.cn"),
                    "unexpected China Graph scope request: {scope}"
                );
                return (
                    200,
                    format!(
                        r#"{{"access_token":"at-cn-graph","refresh_token":"rt-cn-graph-rot","id_token":"{valid_cn_id_token}","token_type":"Bearer","expires_in":3600,"scope":"Mail.ReadWrite Mail.Send"}}"#
                    ),
                );
            }
            if path.starts_with("/v1.0/me/mailFolders/inbox") {
                return (200, r#"{"id":"CN-INBOX-1"}"#.to_owned());
            }
            if path.starts_with("/v1.0/me?") {
                return (
                    200,
                    r#"{"mail":"lin@contoso.partner.onmschina.cn","userPrincipalName":"lin@contoso.partner.onmschina.cn"}"#.to_owned(),
                );
            }
            (404, r#"{"error":{"code":"NotFound"}}"#.to_owned())
        })
        .await;

        let endpoints =
            mock_endpoints_for_cloud(MicrosoftCloud::China21Vianet, http_port, imap_port);

        // 1. Personal + China21Vianet is rejected immediately before network probing.
        let personal_err = verify_imported_token_with_endpoints(
            VerifyMicrosoftTokenParams {
                cloud: MicrosoftCloud::China21Vianet,
                provider_id: PERSONAL_PROVIDER_ID,
                email_address: "lin@outlook.com",
                client_id: CLIENT_A,
                refresh_token: &SecretValue::new("rt-cn-single-tenant".into()),
                client_secret: None,
                protocol: OAuthTokenProtocolPreference::Auto,
                tenant: None,
                preferred_authority: None,
                route: &NetRoute::default(),
                allow_provider_adaptation: true,
            },
            &endpoints,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(personal_err.code, ErrorCode::Validation);
        assert_eq!(personal_err.field.as_deref(), Some("cloud"));

        // 2. Single-tenant 21Vianet Graph token verifies via domain fallback and never probes /consumers or /common.
        let cn_graph = verify_imported_token_with_endpoints(
            VerifyMicrosoftTokenParams {
                cloud: MicrosoftCloud::China21Vianet,
                provider_id: WORK_PROVIDER_ID,
                email_address: "lin@contoso.partner.onmschina.cn",
                client_id: CLIENT_A,
                refresh_token: &SecretValue::new("rt-cn-single-tenant".into()),
                client_secret: None,
                protocol: OAuthTokenProtocolPreference::Auto,
                tenant: None,
                preferred_authority: None,
                route: &NetRoute::default(),
                allow_provider_adaptation: true,
            },
            &endpoints,
        )
        .await
        .expect("China 21Vianet Graph token should verify");
        assert_eq!(cn_graph.protocol, ResolvedOAuthMailProtocol::Graph);
        assert!(
            cn_graph
                .registration
                .registration_id
                .starts_with("ms-token-cn-v1:work:g-rws:pub:contoso.partner.onmschina.cn:")
        );
        assert_eq!(
            cn_graph.authorization.binding.issuer,
            format!("https://login.partner.microsoftonline.cn/{TENANT_GUID}/v2.0")
        );
        {
            let paths = seen_paths.lock().unwrap();
            assert!(
                paths
                    .iter()
                    .all(|p| !p.starts_with("/consumers/") && !p.starts_with("/common/"))
            );
        }

        // 3. 21Vianet Auto mode falls back to 21Vianet IMAP (`partner.outlook.cn` scopes) cleanly.
        let cn_imap = verify_imported_token_with_endpoints(
            VerifyMicrosoftTokenParams {
                cloud: MicrosoftCloud::China21Vianet,
                provider_id: WORK_PROVIDER_ID,
                email_address: "lin@contoso.partner.onmschina.cn",
                client_id: CLIENT_A,
                refresh_token: &SecretValue::new("rt-cn-imap".into()),
                client_secret: None,
                protocol: OAuthTokenProtocolPreference::Auto,
                tenant: None,
                preferred_authority: None,
                route: &NetRoute::default(),
                allow_provider_adaptation: true,
            },
            &endpoints,
        )
        .await
        .expect("China 21Vianet IMAP token should verify");
        assert_eq!(cn_imap.protocol, ResolvedOAuthMailProtocol::ImapSmtp);
        assert!(
            cn_imap
                .registration
                .registration_id
                .starts_with("ms-token-cn-v1:work:i-rws:pub:organizations:")
        );

        // 4. Global `login.microsoftonline.com` id_token issuer on a China Cloud token verification is rejected!
        let cross_iss_err = verify_imported_token_with_endpoints(
            VerifyMicrosoftTokenParams {
                cloud: MicrosoftCloud::China21Vianet,
                provider_id: WORK_PROVIDER_ID,
                email_address: "lin@contoso.partner.onmschina.cn",
                client_id: CLIENT_A,
                refresh_token: &SecretValue::new("rt-cross-cloud-iss".into()),
                client_secret: None,
                protocol: OAuthTokenProtocolPreference::Graph,
                tenant: None,
                preferred_authority: None,
                route: &NetRoute::default(),
                allow_provider_adaptation: true,
            },
            &endpoints,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(cross_iss_err.code, ErrorCode::OAuthInvalidResponse);

        http_task.abort();
        imap_task.abort();
    }
}
