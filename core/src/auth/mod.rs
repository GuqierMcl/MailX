//! Host-independent OAuth primitives. Registrations are trusted application code,
//! never values supplied by a mailbox, MCP caller, or discovery document.
use crate::{
    net::NetRoute,
    secrets::{SecretStore, SecretValue},
};
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;

pub(crate) mod credential;
pub(crate) mod id_token;
pub(crate) mod loopback;
pub(crate) mod transport;

/// Stable diagnostics intentionally exclude URLs, tokens and server response text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OAuthError {
    UnsupportedProvider,
    InvalidRegistration,
    InvalidCallback,
    ExpiredSession,
    Random,
    Network,
    Proxy,
    Tls,
    RateLimited,
    ServerUnavailable,
    Timeout,
    InvalidResponse,
    AuthorizationDenied,
    ReauthenticationRequired,
    Storage,
    /// The mail server refused to open the mailbox with the bearer that was
    /// just issued, so the address or the mailbox's protocol settings are wrong.
    MailboxRefused,
    /// Browser authorization succeeded, but MailX could not reach the mail
    /// server when verifying mailbox access.
    MailboxNetwork,
    /// Browser authorization succeeded, but the configured proxy failed when
    /// connecting to the mail server during mailbox verification.
    MailboxProxy,
    /// Browser authorization succeeded, but the TLS handshake to the mail
    /// server failed during mailbox verification.
    MailboxTls,
    /// Browser authorization succeeded, but verifying mailbox access against
    /// the mail server timed out.
    MailboxTimeout,
    /// The account signed in is a personal one, but the entry is for
    /// organization accounts.
    UsePersonalEntry,
    /// The account signed in belongs to an organization, but the entry is for
    /// personal accounts.
    UseOrganizationEntry,
}

impl OAuthError {
    /// Separates post-authorization mail server connection failures from
    /// HTTPS sign-in / token-exchange failures so the UI can explain which
    /// channel failed without blaming the browser sign-in step.
    pub(crate) const fn into_mailbox_proof_error(self) -> Self {
        match self {
            Self::Network => Self::MailboxNetwork,
            Self::Proxy => Self::MailboxProxy,
            Self::Tls => Self::MailboxTls,
            Self::Timeout => Self::MailboxTimeout,
            other => other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TokenTarget {
    pub resource: Option<String>,
    pub scopes: Vec<String>,
}
impl TokenTarget {
    pub(crate) fn new(resource: Option<String>, mut scopes: Vec<String>) -> Self {
        scopes.sort();
        scopes.dedup();
        Self { resource, scopes }
    }
}
/// Reviewed mail destinations and SASL/REST rules for one provider adapter.
/// OAuth authorization alone never permits forwarding its bearer to arbitrary
/// account-supplied mail servers or login identities.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum MailEndpointPolicy {
    ImapSmtp {
        imap: MailProtocolPolicy,
        smtp: MailProtocolPolicy,
    },
    Graph {
        graph_base_url: Url,
    },
}

impl MailEndpointPolicy {
    pub(crate) fn imap(&self) -> Option<&MailProtocolPolicy> {
        match self {
            Self::ImapSmtp { imap, .. } => Some(imap),
            Self::Graph { .. } => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn smtp(&self) -> Option<&MailProtocolPolicy> {
        match self {
            Self::ImapSmtp { smtp, .. } => Some(smtp),
            Self::Graph { .. } => None,
        }
    }

    pub(crate) fn graph_base_url(&self) -> Option<&Url> {
        match self {
            Self::Graph { graph_base_url } => Some(graph_base_url),
            Self::ImapSmtp { .. } => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn imap_mut(&mut self) -> &mut MailProtocolPolicy {
        match self {
            Self::ImapSmtp { imap, .. } => imap,
            Self::Graph { .. } => panic!("imap_mut called on Graph mail policy"),
        }
    }

    #[cfg(test)]
    pub(crate) fn smtp_mut(&mut self) -> &mut MailProtocolPolicy {
        match self {
            Self::ImapSmtp { smtp, .. } => smtp,
            Self::Graph { .. } => panic!("smtp_mut called on Graph mail policy"),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MailProtocolPolicy {
    pub host: String,
    pub port: u16,
    pub tls: crate::accounts::types::TlsMode,
    pub login: MailLoginPolicy,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "username", rename_all = "camelCase")]
pub(crate) enum MailLoginPolicy {
    Mailbox,
    Fixed(String),
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProviderRegistration {
    pub id: String,
    pub client_id: String,
    pub registration_id: String,
    pub mail_policy: MailEndpointPolicy,
    pub authorization_endpoint: Url,
    pub token_endpoint: Url,
    #[serde(default)]
    pub device_authorization_endpoint: Option<Url>,
    pub scopes: Vec<String>,
    pub resource: Option<String>,
    #[serde(default)]
    pub allowed_targets: Vec<TokenTarget>,
    /// Path of the redirect URI registered with the provider, such as
    /// `/callback`. Providers ignore only the port of a loopback redirect, so
    /// the path is fixed by the registration. Empty means no path at all.
    #[serde(default)]
    pub redirect_path: String,
    /// Custom-scheme redirect URI registered for mobile native auth sessions
    /// (such as `mailx://oauth/callback`). Never supplied by callers.
    #[serde(default)]
    pub mobile_redirect_uri: Option<String>,
    /// Static parameters appended to the authorization request. They come from
    /// reviewed code only and may not replace a parameter the flow sets itself.
    #[serde(default)]
    pub extra_authorize_params: Vec<(String, String)>,
    /// Whether the authorization request carries the account address as
    /// `login_hint`, so the provider can preselect the account.
    #[serde(default)]
    pub login_hint: bool,
    /// Whether the token endpoint requires `client_secret` on code exchange and
    /// refresh (e.g. Google Cloud Desktop app clients). The secret itself is
    /// never persisted in `ProviderRegistration`; it lives only in `SecretStore`.
    #[serde(default)]
    pub requires_client_secret: bool,
    /// Whether to omit `scope` on default-target `grant_type=refresh_token`
    /// requests (recommended by Google OAuth 2.0 so granted scopes are inherited).
    #[serde(default)]
    pub omit_refresh_scope: bool,
}
/// Validates a registered custom-scheme redirect URI for mobile native auth
/// sessions (e.g. `mailx://oauth/callback`). Rejects web/unsafe schemes,
/// embedded credentials, query parameters, fragments, or empty targets.
fn validate_mobile_redirect_uri(raw: &str) -> Result<Url, OAuthError> {
    if raw.is_empty() || raw.len() > 256 || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(OAuthError::InvalidRegistration);
    }
    let parsed = Url::parse(raw).map_err(|_| OAuthError::InvalidRegistration)?;
    if matches!(
        parsed.scheme(),
        "http" | "https" | "file" | "javascript" | "data" | "about" | "blob"
    ) {
        return Err(OAuthError::InvalidRegistration);
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || (parsed.host().is_none() && (parsed.path().is_empty() || parsed.path() == "/"))
    {
        return Err(OAuthError::InvalidRegistration);
    }
    Ok(parsed)
}

/// Compares the redirect target (scheme, host, port, and path) without relying
/// on `Url::origin()`, which produces opaque non-equal origins for custom
/// schemes such as `mailx://oauth/callback` under the WHATWG URL standard.
fn same_redirect_target(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host() == b.host()
        && a.port_or_known_default() == b.port_or_known_default()
        && a.path() == b.path()
}

/// Validates a registered provider endpoint (no credentials, query, or fragment).
fn validate_registered_endpoint(endpoint: &Url) -> Result<(), OAuthError> {
    if endpoint.scheme() == "https"
        && endpoint.host_str().is_some()
        && endpoint.username().is_empty()
        && endpoint.password().is_none()
        && endpoint.fragment().is_none()
        && endpoint.query().is_none()
    {
        return Ok(());
    }
    #[cfg(test)]
    if endpoint.scheme() == "http"
        && endpoint.host_str() == Some("127.0.0.1")
        && endpoint.username().is_empty()
        && endpoint.password().is_none()
        && endpoint.fragment().is_none()
        && endpoint.query().is_none()
    {
        return Ok(());
    }
    Err(OAuthError::InvalidRegistration)
}

/// Validates a user-facing verification URI returned by a device authorization endpoint.
fn validate_verification_url(raw: &str) -> Result<String, OAuthError> {
    let parsed = Url::parse(raw).map_err(|_| OAuthError::InvalidResponse)?;
    let https_ok = parsed.scheme() == "https";
    #[cfg(test)]
    let test_loopback_ok = parsed.scheme() == "http" && parsed.host_str() == Some("127.0.0.1");
    #[cfg(not(test))]
    let test_loopback_ok = false;
    if !(https_ok || test_loopback_ok)
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return Err(OAuthError::InvalidResponse);
    }
    Ok(parsed.to_string())
}

/// Authorization parameters the flow sets itself.
const RESERVED_AUTHORIZE_PARAMS: &[&str] = &[
    "response_type",
    "client_id",
    "redirect_uri",
    "scope",
    "state",
    "code_challenge",
    "code_challenge_method",
    "resource",
    "nonce",
    "login_hint",
];
impl ProviderRegistration {
    /// The exact `redirect_uri` text for a loopback listener on `port`. The
    /// same string goes into the authorization and token requests; an empty
    /// path yields no trailing slash.
    pub(crate) fn redirect_uri(&self, port: u16) -> String {
        format!("http://127.0.0.1:{port}{}", self.redirect_path)
    }
    /// The mail connection settings this entry allows for `mailbox`, so callers
    /// take servers/endpoints from the reviewed registration instead of supplying them.
    pub(crate) fn mail_connection(&self, mailbox: &str) -> crate::accounts::types::MailConnection {
        match &self.mail_policy {
            MailEndpointPolicy::ImapSmtp { imap, smtp } => {
                let mailbox = mailbox.trim();
                let connection =
                    |policy: &MailProtocolPolicy| crate::accounts::types::ConnectionConfig {
                        host: policy.host.clone(),
                        port: policy.port,
                        tls: policy.tls,
                        username: match &policy.login {
                            MailLoginPolicy::Mailbox => mailbox.to_owned(),
                            MailLoginPolicy::Fixed(username) => username.clone(),
                        },
                        trusted_certificate: None,
                    };
                crate::accounts::types::MailConnection::ImapSmtp {
                    imap: connection(imap),
                    smtp: connection(smtp),
                }
            }
            MailEndpointPolicy::Graph { .. } => crate::accounts::types::MailConnection::Graph {
                backend: crate::accounts::types::GraphBackend::Graph,
            },
        }
    }
    pub(crate) fn graph_base_url(&self) -> Option<&Url> {
        self.mail_policy.graph_base_url()
    }
    #[cfg(test)]
    pub(crate) fn mail_connections(
        &self,
        mailbox: &str,
    ) -> (
        crate::accounts::types::ConnectionConfig,
        crate::accounts::types::ConnectionConfig,
    ) {
        match self.mail_connection(mailbox) {
            crate::accounts::types::MailConnection::ImapSmtp { imap, smtp } => (imap, smtp),
            _ => panic!("mail_connections called on non-IMAP OAuth registration"),
        }
    }
    pub(crate) fn validate_connection_target(
        &self,
        mailbox: &str,
        connection: &crate::accounts::types::MailConnection,
        graph_base_url: Option<&str>,
    ) -> Result<(), OAuthError> {
        match (&self.mail_policy, connection) {
            (
                MailEndpointPolicy::ImapSmtp { .. },
                crate::accounts::types::MailConnection::ImapSmtp { imap, smtp },
            ) => self.validate_mail_target(mailbox, imap, smtp),
            (
                MailEndpointPolicy::Graph { .. },
                crate::accounts::types::MailConnection::Graph { .. },
            ) => {
                let mailbox = mailbox.trim().to_ascii_lowercase();
                if mailbox.is_empty() || mailbox.chars().any(char::is_control) {
                    return Err(OAuthError::InvalidRegistration);
                }
                let Some(actual_str) = graph_base_url else {
                    return Err(OAuthError::InvalidRegistration);
                };
                let actual = Url::parse(actual_str).map_err(|_| OAuthError::InvalidRegistration)?;
                self.validate_graph_target(&actual)
            }
            _ => Err(OAuthError::InvalidRegistration),
        }
    }
    pub(crate) fn validate_graph_target(&self, base_url: &Url) -> Result<(), OAuthError> {
        let Some(expected) = self.mail_policy.graph_base_url() else {
            return Err(OAuthError::InvalidRegistration);
        };
        validate_registered_endpoint(base_url)?;
        if base_url.scheme() != expected.scheme()
            || base_url.host() != expected.host()
            || base_url.port_or_known_default() != expected.port_or_known_default()
            || base_url.path().trim_end_matches('/') != expected.path().trim_end_matches('/')
        {
            return Err(OAuthError::InvalidRegistration);
        }
        Ok(())
    }
    pub(crate) fn validate_mail_target(
        &self,
        mailbox: &str,
        imap: &crate::accounts::types::ConnectionConfig,
        smtp: &crate::accounts::types::ConnectionConfig,
    ) -> Result<(), OAuthError> {
        let MailEndpointPolicy::ImapSmtp {
            imap: imap_policy,
            smtp: smtp_policy,
        } = &self.mail_policy
        else {
            return Err(OAuthError::InvalidRegistration);
        };
        let mailbox = mailbox.trim().to_ascii_lowercase();
        if mailbox.is_empty() || mailbox.chars().any(char::is_control) {
            return Err(OAuthError::InvalidRegistration);
        }
        for (policy, connection) in [(imap_policy, imap), (smtp_policy, smtp)] {
            let login_matches = match &policy.login {
                MailLoginPolicy::Mailbox => connection.username.eq_ignore_ascii_case(&mailbox),
                MailLoginPolicy::Fixed(username) => {
                    !username.is_empty() && connection.username == *username
                }
            };
            // Reviewed provider servers carry publicly trusted certificates;
            // a bearer is never sent to a user-trusted one.
            if connection.host != policy.host
                || connection.port != policy.port
                || connection.tls != policy.tls
                || connection.trusted_certificate.is_some()
                || !login_matches
            {
                return Err(OAuthError::InvalidRegistration);
            }
        }
        Ok(())
    }
    /// OpenID Connect is requested, so the flow sends a nonce and the verifier
    /// can rely on the `id_token`.
    fn requests_openid(&self) -> bool {
        self.scopes.iter().any(|s| s == "openid")
    }
    pub(crate) fn default_target(&self) -> TokenTarget {
        TokenTarget::new(self.resource.clone(), self.scopes.clone())
    }
    fn permits(&self, target: &TokenTarget) -> bool {
        *target == self.default_target()
            || self
                .allowed_targets
                .iter()
                .any(|t| TokenTarget::new(t.resource.clone(), t.scopes.clone()) == *target)
    }

    pub(crate) fn validate(&self) -> Result<(), OAuthError> {
        if self.id.is_empty()
            || self.client_id.is_empty()
            || self.registration_id.is_empty()
            || self.scopes.is_empty()
        {
            return Err(OAuthError::InvalidRegistration);
        }
        match &self.mail_policy {
            MailEndpointPolicy::ImapSmtp { imap, smtp } => {
                for policy in [imap, smtp] {
                    if policy.host.is_empty()
                        || policy.host.len() > 253
                        || policy
                            .host
                            .chars()
                            .any(|c| c.is_whitespace() || c.is_control())
                        || policy.port == 0
                        || matches!(&policy.login, MailLoginPolicy::Fixed(name) if name.is_empty() || name.chars().any(char::is_control))
                    {
                        return Err(OAuthError::InvalidRegistration);
                    }
                }
            }
            MailEndpointPolicy::Graph { graph_base_url } => {
                validate_registered_endpoint(graph_base_url)?;
            }
        }
        for endpoint in [&self.authorization_endpoint, &self.token_endpoint]
            .into_iter()
            .chain(self.device_authorization_endpoint.iter())
        {
            validate_registered_endpoint(endpoint)?;
        }
        if let Some(mobile_redirect_uri) = &self.mobile_redirect_uri {
            let _ = validate_mobile_redirect_uri(mobile_redirect_uri)?;
        }
        if !(self.redirect_path.is_empty()
            || self.redirect_path.len() <= 128
                && self.redirect_path.starts_with('/')
                && !self.redirect_path.starts_with("//")
                && !self
                    .redirect_path
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '?' | '#' | '\\')))
            || self.extra_authorize_params.len() > 8
            || self.extra_authorize_params.iter().any(|(key, value)| {
                key.is_empty()
                    || key.len() > 64
                    || value.len() > 512
                    || RESERVED_AUTHORIZE_PARAMS.contains(&key.as_str())
                    || key.chars().any(char::is_control)
                    || value.chars().any(char::is_control)
            })
        {
            return Err(OAuthError::InvalidRegistration);
        }
        if self
            .scopes
            .iter()
            .any(|s| s.is_empty() || s.chars().any(char::is_whitespace))
            || self
                .resource
                .as_ref()
                .is_some_and(|r| r.is_empty() || r.len() > 4096 || r.chars().any(char::is_control))
        {
            return Err(OAuthError::InvalidRegistration);
        }
        for target in
            std::iter::once(self.default_target()).chain(self.allowed_targets.iter().cloned())
        {
            if target.scopes.is_empty()
                || target.scopes.len() > 64
                || target
                    .scopes
                    .iter()
                    .any(|s| s.is_empty() || s.len() > 256 || s.chars().any(char::is_whitespace))
                || target.resource.as_ref().is_some_and(|r| {
                    r.is_empty() || r.len() > 4096 || r.chars().any(char::is_control)
                })
            {
                return Err(OAuthError::InvalidRegistration);
            }
        }
        Ok(())
    }
}

/// One reviewed OAuth provider entry. Several entries may share a client ID
/// and differ in their endpoints, so an entry is identified by the id of its
/// registration, never by the client ID. Implementations live in
/// `crate::providers`; this module stays provider-neutral.
pub(crate) trait OAuthProvider: Send + Sync {
    fn registration(&self) -> &ProviderRegistration;
    fn identity_verifier(&self) -> Arc<dyn IdentityVerifier>;
    /// Optionally recognizes a mail server rejection of a fresh bearer as an
    /// administrator's decision to turn the protocol off. Only structured
    /// fields are passed in, never server text.
    fn classify_rejection(&self, _rejection: &MailRejection<'_>) -> Option<RejectionKind> {
        None
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MailProtocol {
    Imap,
    Smtp,
}
/// The structured parts of a mail server's refusal of an OAuth login.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "`imap_code` is read only by providers whose IMAP server reports a distinguishable code"
    )
)]
pub(crate) struct MailRejection<'a> {
    pub protocol: MailProtocol,
    /// SMTP reply code.
    pub smtp_code: Option<u16>,
    /// RFC 3463 status from the start of an SMTP reply, e.g. `(5, 7, 3)`.
    pub enhanced_status: Option<(u8, u8, u8)>,
    /// IMAP response code atom such as `AUTHENTICATIONFAILED`, upper case.
    pub imap_code: Option<&'a str>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RejectionKind {
    /// The organization turned this protocol or sign-in method off. Signing in
    /// again cannot help, so neither a retry nor reauthorization is offered.
    ProtocolDisabledByAdministrator,
}
/// What one token exchange produced, for identity checks. The `id_token` is
/// held only for the duration of verification and is never persisted or logged.
pub(crate) struct IdentityEvidence<'a> {
    pub access_token: &'a SecretValue,
    pub id_token: Option<&'a SecretValue>,
    /// The nonce sent in the authorization request, when it carried one.
    pub nonce: Option<&'a str>,
    pub client_id: &'a str,
}
impl IdentityEvidence<'_> {
    /// Claims of the exchange's `id_token`, checked against the client and nonce.
    pub(crate) fn id_token_claims(&self) -> Result<id_token::IdTokenClaims, OAuthError> {
        let token = self.id_token.ok_or(OAuthError::InvalidResponse)?;
        id_token::parse_id_token(token, self.client_id, self.nonce)
    }
}
type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;
/// Only reviewed provider adapters implement this boundary. A token response
/// alone cannot prove which mailbox the user authorized, so identity is split
/// in two: what the sign-in says (a hint), and what the mail server accepts
/// (the proof).
pub(crate) trait IdentityVerifier: Send + Sync {
    /// Checks the token exchange and returns who signed in. The mailbox in the
    /// result is only a hint taken from claims, never proof.
    fn check<'a>(
        &'a self,
        evidence: &'a IdentityEvidence<'a>,
        route: &'a NetRoute,
    ) -> BoxFuture<'a, Result<CheckedIdentity, OAuthError>>;
    /// Proves that `mailbox` opens with `bearer` on the provider's reviewed
    /// mail server. A refused login is [`OAuthError::MailboxRefused`].
    fn prove_mailbox<'a>(
        &'a self,
        route: &'a NetRoute,
        bearer: &'a SecretValue,
        mailbox: &'a str,
    ) -> BoxFuture<'a, Result<(), OAuthError>>;
    /// Optionally adapts the active provider registration for a new sign-in
    /// based on the verified identity (e.g. classifying `/common/` Microsoft
    /// sign-ins into personal vs organization entries without bouncing the user).
    /// Never called during reauthorization of an existing account.
    fn adapt_registration(
        &self,
        _current: &ProviderRegistration,
        _identity: &CheckedIdentity,
    ) -> Option<ProviderRegistration> {
        None
    }
}
/// The issuer is whatever the verifier established for this grant. With
/// multi-tenant endpoints it differs per tenant, so it is not a registration
/// constant. `mailbox_hint` is address-shaped text from claims; the flow only
/// trusts a mailbox after [`IdentityVerifier::prove_mailbox`] accepted it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckedIdentity {
    pub issuer: String,
    pub subject: String,
    pub mailbox_hint: Option<String>,
}
/// The address text of `text`, when it looks like one: a single `@` between a
/// non-empty name and domain, no spaces or control characters, a sane length.
/// It says nothing about whether the mailbox exists or belongs to anyone.
pub(crate) fn address_shaped(text: &str) -> Option<String> {
    let text = text.trim();
    let (name, domain) = text.split_once('@')?;
    (text.len() <= 254
        && !name.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && !text.chars().any(|c| c.is_whitespace() || c.is_control()))
    .then(|| text.to_owned())
}
/// A signed-in grant: tokens and the checked identity, with the mailbox either
/// proven or still to be supplied. Tokens never leave this value except
/// through [`SignedIn::authorization`].
#[derive(Clone)]
pub(crate) struct SignedIn {
    provider: ProviderRegistration,
    tokens: TokenSet,
    identity: CheckedIdentity,
    mailbox: Option<String>,
}
impl SignedIn {
    /// The mailbox the mail server accepted, once there is one.
    pub(crate) fn mailbox(&self) -> Option<&str> {
        self.mailbox.as_deref()
    }
    pub(crate) fn identity(&self) -> &CheckedIdentity {
        &self.identity
    }
    pub(crate) fn registration(&self) -> &ProviderRegistration {
        &self.provider
    }
    /// Proves `mailbox` with this grant's own access token. Only a proven
    /// mailbox is recorded; whatever the user typed is never trusted before.
    pub(crate) async fn prove(
        &mut self,
        verifier: &dyn IdentityVerifier,
        route: &NetRoute,
        mailbox: &str,
    ) -> Result<(), OAuthError> {
        let mailbox = address_shaped(mailbox).ok_or(OAuthError::MailboxRefused)?;
        let is_mail_port = self.provider.mail_policy.imap().is_some();
        let result = tokio::time::timeout(
            Duration::from_secs(30),
            verifier.prove_mailbox(route, &self.tokens.access_token, &mailbox),
        )
        .await
        .map_err(|_| {
            if is_mail_port {
                OAuthError::MailboxTimeout
            } else {
                OAuthError::Timeout
            }
        })?;
        if is_mail_port {
            result.map_err(OAuthError::into_mailbox_proof_error)?;
        } else {
            result?;
        }
        self.mailbox = Some(mailbox);
        Ok(())
    }
    /// Constructs a `SignedIn` state from an already-verified authorization
    /// (for example an imported OAuth refresh-token grant) so it can be held
    /// in an interactive session until account creation consumes it.
    pub(crate) fn from_verified(
        provider: ProviderRegistration,
        authorization: VerifiedAuthorization,
    ) -> Self {
        let mailbox = authorization.binding.mailbox;
        Self {
            provider,
            tokens: authorization.tokens,
            identity: CheckedIdentity {
                issuer: authorization.binding.issuer,
                subject: authorization.binding.subject,
                mailbox_hint: Some(mailbox.clone()),
            },
            mailbox: Some(mailbox),
        }
    }
    /// The grant for account creation or reauthorization. Needs a proven mailbox.
    pub(crate) fn authorization(&self) -> Result<VerifiedAuthorization, OAuthError> {
        let mailbox = self.mailbox.clone().ok_or(OAuthError::MailboxRefused)?;
        let identity = &self.identity;
        if identity.issuer.is_empty()
            || identity.issuer.len() > 2048
            || identity.issuer.chars().any(char::is_control)
            || identity.subject.is_empty()
            || identity.subject.len() > 4096
            || identity.subject.chars().any(char::is_control)
            || mailbox.len() > 512
        {
            return Err(OAuthError::InvalidResponse);
        }
        Ok(VerifiedAuthorization {
            binding: GrantBinding {
                provider_id: self.provider.id.clone(),
                issuer: identity.issuer.clone(),
                client_registration_id: self.provider.registration_id.clone(),
                client_id: self.provider.client_id.clone(),
                subject: identity.subject.clone(),
                mailbox,
                grant_id: uuid::Uuid::new_v4().to_string(),
                generation: 1,
                resource: self.provider.resource.clone(),
                scopes: self.provider.scopes.clone(),
            },
            tokens: self.tokens.clone(),
        })
    }
}
pub(crate) struct VerifiedAuthorization {
    pub(crate) binding: GrantBinding,
    pub(crate) tokens: TokenSet,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct GrantBinding {
    pub provider_id: String,
    /// Verified for this grant; never taken from the registration.
    pub issuer: String,
    pub client_registration_id: String,
    pub client_id: String,
    pub subject: String,
    pub mailbox: String,
    pub grant_id: String,
    pub generation: u64,
    pub resource: Option<String>,
    pub scopes: Vec<String>,
}
/// Consumed on every callback attempt, including malformed or mismatched state.
pub(crate) struct OAuthSession {
    provider: ProviderRegistration,
    client_secret: Option<SecretValue>,
    redirect: Url,
    redirect_uri: String,
    nonce: Option<String>,
    state: oauth2::CsrfToken,
    verifier: SecretValue,
    deadline: Instant,
}
fn validate_session_client_secret(
    provider: &ProviderRegistration,
    client_secret: &Option<SecretValue>,
) -> Result<(), OAuthError> {
    match (provider.requires_client_secret, client_secret) {
        (true, Some(secret)) => {
            let value = secret.expose_secret();
            if value.is_empty()
                || value.len() > 4096
                || value.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(OAuthError::InvalidRegistration);
            }
            Ok(())
        }
        (false, None) => Ok(()),
        _ => Err(OAuthError::InvalidRegistration),
    }
}
impl OAuthSession {
    /// `redirect_uri` is the exact text from the loopback listener. `login_hint`
    /// is the validated account address; it is sent only when the registration
    /// opts in.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Public-client convenience wrapper used by tests")
    )]
    pub(crate) fn begin(
        provider: ProviderRegistration,
        redirect_uri: &str,
        login_hint: Option<&str>,
    ) -> Result<(Self, Url), OAuthError> {
        Self::begin_with_secret(provider, None, redirect_uri, login_hint)
    }
    pub(crate) fn begin_with_secret(
        provider: ProviderRegistration,
        client_secret: Option<SecretValue>,
        redirect_uri: &str,
        login_hint: Option<&str>,
    ) -> Result<(Self, Url), OAuthError> {
        provider.validate()?;
        validate_session_client_secret(&provider, &client_secret)?;
        let redirect = Url::parse(redirect_uri).map_err(|_| OAuthError::InvalidRegistration)?;
        if redirect.scheme() != "http"
            || redirect.host_str() != Some("127.0.0.1")
            || redirect.port().is_none()
            || !redirect.username().is_empty()
            || redirect.password().is_some()
            || redirect.query().is_some()
            || redirect.fragment().is_some()
            || redirect_uri != provider.redirect_uri(redirect.port().unwrap_or_default())
        {
            return Err(OAuthError::InvalidRegistration);
        }
        Self::begin_with_redirect(
            provider,
            client_secret,
            redirect,
            redirect_uri.to_owned(),
            login_hint,
        )
    }
    #[cfg(test)]
    pub(crate) fn begin_mobile(
        provider: ProviderRegistration,
        login_hint: Option<&str>,
    ) -> Result<(Self, Url), OAuthError> {
        Self::begin_mobile_with_secret(provider, None, login_hint)
    }
    pub(crate) fn begin_mobile_with_secret(
        provider: ProviderRegistration,
        client_secret: Option<SecretValue>,
        login_hint: Option<&str>,
    ) -> Result<(Self, Url), OAuthError> {
        provider.validate()?;
        validate_session_client_secret(&provider, &client_secret)?;
        let raw_redirect = provider
            .mobile_redirect_uri
            .clone()
            .ok_or(OAuthError::UnsupportedProvider)?;
        let redirect = validate_mobile_redirect_uri(&raw_redirect)?;
        Self::begin_with_redirect(provider, client_secret, redirect, raw_redirect, login_hint)
    }
    fn begin_with_redirect(
        provider: ProviderRegistration,
        client_secret: Option<SecretValue>,
        redirect: Url,
        redirect_uri: String,
        login_hint: Option<&str>,
    ) -> Result<(Self, Url), OAuthError> {
        let state = oauth2::CsrfToken::new_random();
        let (challenge, verifier) = oauth2::PkceCodeChallenge::new_random_sha256();
        let challenge = challenge.as_str().to_owned();
        let verifier = SecretValue::new(verifier.secret().clone());
        let mut authorization = provider.authorization_endpoint.clone();
        authorization.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", &provider.client_id),
            ("redirect_uri", &redirect_uri),
            ("scope", &provider.scopes.join(" ")),
            ("state", state.secret()),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
        if let Some(resource) = &provider.resource {
            authorization
                .query_pairs_mut()
                .append_pair("resource", resource);
        }
        let nonce = provider
            .requests_openid()
            .then(|| oauth2::CsrfToken::new_random().secret().clone());
        if let Some(nonce) = &nonce {
            authorization.query_pairs_mut().append_pair("nonce", nonce);
        }
        if provider.login_hint
            && let Some(hint) = login_hint
        {
            if hint.is_empty() || hint.len() > 320 || hint.chars().any(char::is_control) {
                return Err(OAuthError::InvalidRegistration);
            }
            authorization
                .query_pairs_mut()
                .append_pair("login_hint", hint);
        }
        authorization
            .query_pairs_mut()
            .extend_pairs(&provider.extra_authorize_params);
        Ok((
            Self {
                provider,
                client_secret,
                redirect,
                redirect_uri,
                nonce,
                state,
                verifier,
                deadline: Instant::now() + Duration::from_secs(300),
            },
            authorization,
        ))
    }
    pub(crate) async fn complete(
        self,
        callback: &Url,
        route: &NetRoute,
        verifier: &dyn IdentityVerifier,
        known_mailbox: Option<&str>,
    ) -> Result<SignedIn, OAuthError> {
        if Instant::now() >= self.deadline {
            return Err(OAuthError::ExpiredSession);
        }
        if !same_redirect_target(callback, &self.redirect)
            || callback.fragment().is_some()
            || !callback.username().is_empty()
            || callback.password().is_some()
        {
            return Err(OAuthError::InvalidCallback);
        }
        let pairs: Vec<_> = callback.query_pairs().collect();
        let single = |key: &str| -> Result<Option<String>, OAuthError> {
            let values: Vec<_> = pairs.iter().filter(|(k, _)| k == key).collect();
            if values.len() > 1 {
                return Err(OAuthError::InvalidCallback);
            }
            Ok(values.first().map(|(_, v)| v.to_string()))
        };
        let received_state = single("state")?.ok_or(OAuthError::InvalidCallback)?;
        if oauth2::CsrfToken::new(received_state) != self.state {
            return Err(OAuthError::InvalidCallback);
        }
        if single("error")?.is_some() {
            return Err(OAuthError::AuthorizationDenied);
        }
        let code = single("code")?
            .filter(|s| !s.is_empty() && s.len() <= 8192)
            .ok_or(OAuthError::InvalidCallback)?;
        let body = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            if let Some(resource) = &self.provider.resource {
                form.append_pair("resource", resource);
            }
            if let Some(secret) = &self.client_secret {
                form.append_pair("client_secret", secret.expose_secret());
            }
            form.extend_pairs([
                ("grant_type", "authorization_code"),
                ("client_id", &self.provider.client_id),
                ("code", &code),
                ("redirect_uri", &self.redirect_uri),
                ("code_verifier", self.verifier.expose_secret()),
            ])
            .finish()
        };
        let mut exchange = transport::exchange(
            route,
            &self.provider.token_endpoint,
            body,
            None,
            &self.provider.scopes,
        )
        .await?;
        exchange.tokens.client_secret = self.client_secret;
        finalize_exchange(
            self.provider,
            exchange,
            self.nonce.as_deref(),
            route,
            verifier,
            known_mailbox,
        )
        .await
    }
}

async fn finalize_exchange(
    mut provider: ProviderRegistration,
    exchange: transport::ExchangeResponse,
    nonce: Option<&str>,
    route: &NetRoute,
    verifier: &dyn IdentityVerifier,
    known_mailbox: Option<&str>,
) -> Result<SignedIn, OAuthError> {
    let transport::ExchangeResponse { tokens, id_token } = exchange;
    if tokens.refresh_token.is_none() {
        return Err(OAuthError::InvalidResponse);
    }
    let evidence = IdentityEvidence {
        access_token: &tokens.access_token,
        id_token: id_token.as_ref(),
        nonce,
        client_id: &provider.client_id,
    };
    let mut identity =
        tokio::time::timeout(Duration::from_secs(30), verifier.check(&evidence, route))
            .await
            .map_err(|_| OAuthError::Timeout)??;
    drop(id_token);
    if known_mailbox.is_none()
        && let Some(adapted) = verifier.adapt_registration(&provider, &identity)
    {
        adapted.validate()?;
        provider = adapted;
    }
    identity.mailbox_hint = identity.mailbox_hint.as_deref().and_then(address_shaped);
    let hint = identity.mailbox_hint.clone();
    let mut signed = SignedIn {
        provider,
        tokens,
        identity,
        mailbox: None,
    };
    match known_mailbox {
        // Reauthorization: the account's own address is the only mailbox
        // this sign-in may serve, so a refusal is an error.
        Some(mailbox) => signed.prove(verifier, route, mailbox).await?,
        // New account: try the sign-in's address, and leave the mailbox
        // open for the user to name when the server does not accept it.
        None => {
            if let Some(hint) = hint {
                match signed.prove(verifier, route, &hint).await {
                    Ok(()) => {}
                    Err(OAuthError::MailboxRefused)
                        if signed.provider.mail_policy.imap().is_some() => {}
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(signed)
}

pub(crate) struct DeviceAuthorizationPrompt {
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub user_code: String,
    pub expires_in_secs: u64,
    pub interval_secs: u64,
}

/// OAuth 2.0 Device Authorization Grant (RFC 8628) session for remote hosts
/// that cannot receive browser `127.0.0.1` callbacks.
pub(crate) struct DeviceCodeSession {
    provider: ProviderRegistration,
    client_secret: Option<SecretValue>,
    device_code: SecretValue,
    interval: Duration,
    deadline: Instant,
}

impl DeviceCodeSession {
    #[cfg(test)]
    pub(crate) async fn begin(
        provider: ProviderRegistration,
        route: &NetRoute,
    ) -> Result<(Self, DeviceAuthorizationPrompt), OAuthError> {
        if provider.requires_client_secret {
            return Err(OAuthError::UnsupportedProvider);
        }
        Self::begin_with_secret(provider, None, route).await
    }

    pub(crate) async fn begin_with_secret(
        provider: ProviderRegistration,
        client_secret: Option<SecretValue>,
        route: &NetRoute,
    ) -> Result<(Self, DeviceAuthorizationPrompt), OAuthError> {
        provider.validate()?;
        let endpoint = provider
            .device_authorization_endpoint
            .as_ref()
            .ok_or(OAuthError::UnsupportedProvider)?;
        validate_session_client_secret(&provider, &client_secret)?;
        let grant =
            transport::request_device_code(route, endpoint, &provider.client_id, &provider.scopes)
                .await?;
        let verification_uri = validate_verification_url(&grant.verification_uri)?;
        let verification_uri_complete = grant
            .verification_uri_complete
            .as_deref()
            .map(validate_verification_url)
            .transpose()?;
        let expires_in_secs = grant.expires_in.clamp(30, 900);
        let interval_secs = grant.interval.clamp(2, 30);
        let deadline = Instant::now() + Duration::from_secs(expires_in_secs);
        Ok((
            Self {
                provider,
                client_secret,
                device_code: grant.device_code,
                interval: Duration::from_secs(interval_secs),
                deadline,
            },
            DeviceAuthorizationPrompt {
                verification_uri,
                verification_uri_complete,
                user_code: grant.user_code,
                expires_in_secs,
                interval_secs,
            },
        ))
    }

    pub(crate) async fn poll_complete(
        mut self,
        route: &NetRoute,
        verifier: &dyn IdentityVerifier,
        known_mailbox: Option<&str>,
    ) -> Result<SignedIn, OAuthError> {
        loop {
            let now = Instant::now();
            if now >= self.deadline {
                return Err(OAuthError::ExpiredSession);
            }
            let remaining = self.deadline.saturating_duration_since(now);
            let wait = if cfg!(test) {
                Duration::from_millis(20).min(remaining)
            } else {
                self.interval.min(remaining)
            };
            tokio::time::sleep(wait).await;
            if Instant::now() >= self.deadline {
                return Err(OAuthError::ExpiredSession);
            }
            match transport::poll_device_token(
                route,
                &self.provider.token_endpoint,
                &self.provider.client_id,
                self.client_secret.as_ref(),
                &self.device_code,
                &self.provider.scopes,
            )
            .await?
            {
                transport::DeviceTokenPoll::Pending => continue,
                transport::DeviceTokenPoll::SlowDown => {
                    self.interval =
                        (self.interval + Duration::from_secs(5)).min(Duration::from_secs(30));
                }
                transport::DeviceTokenPoll::Granted(mut exchange) => {
                    exchange.tokens.client_secret = self.client_secret;
                    return finalize_exchange(
                        self.provider,
                        exchange,
                        None,
                        route,
                        verifier,
                        known_mailbox,
                    )
                    .await;
                }
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct TokenSet {
    pub access_token: SecretValue,
    pub refresh_token: Option<SecretValue>,
    pub expires_at: u64,
    pub target: Option<TokenTarget>,
    pub scopes: Vec<String>,
    /// Optional OAuth client secret stored alongside the grant in `SecretStore`
    /// for providers whose desktop clients require it on token refresh.
    pub client_secret: Option<SecretValue>,
}
impl std::fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TokenSet([REDACTED])")
    }
}
impl TokenSet {
    /// What is kept in the credential store: the refresh token, the granted
    /// scopes, the target they were issued for, and (when required by the
    /// provider) the user-supplied client secret. Access tokens stay in
    /// memory. Some providers issue access tokens of well over a thousand
    /// characters, and Windows Credential Manager holds at most 2560 bytes per
    /// item (about 1280 characters, stored as UTF-16), so keeping both would
    /// not fit. After a restart the first use refreshes instead.
    ///
    /// A refresh token that alone exceeds the store's limit makes the write
    /// fail (the Windows adapter returns an error rather than truncating); the
    /// token manager reports that as [`OAuthError::Storage`].
    pub(crate) fn encode_secret(&self) -> Result<SecretValue, OAuthError> {
        let mut obj = serde_json::Map::new();
        obj.insert(
            "refresh_token".into(),
            serde_json::to_value(self.refresh_token.as_ref().map(SecretValue::expose_secret))
                .map_err(|_| OAuthError::Storage)?,
        );
        obj.insert(
            "scopes".into(),
            serde_json::to_value(&self.scopes).map_err(|_| OAuthError::Storage)?,
        );
        obj.insert(
            "target".into(),
            serde_json::to_value(&self.target).map_err(|_| OAuthError::Storage)?,
        );
        if let Some(secret) = &self.client_secret {
            obj.insert(
                "client_secret".into(),
                serde_json::Value::String(secret.expose_secret().to_owned()),
            );
        }
        Ok(SecretValue::new(
            serde_json::to_string(&serde_json::Value::Object(obj))
                .map_err(|_| OAuthError::Storage)?,
        ))
    }
    /// Restores a stored grant. The access token is empty and already expired,
    /// so the first resolution refreshes.
    pub(crate) fn decode_secret(value: &SecretValue) -> Result<Self, OAuthError> {
        if value.expose_secret().len() > 131072 {
            return Err(OAuthError::Storage);
        }
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Stored {
            refresh_token: Option<SecretValue>,
            scopes: Vec<String>,
            #[serde(default)]
            target: Option<TokenTarget>,
            #[serde(default)]
            client_secret: Option<SecretValue>,
        }
        let value: Stored =
            serde_json::from_str(value.expose_secret()).map_err(|_| OAuthError::Storage)?;
        if value.refresh_token.as_ref().is_some_and(|r| {
            r.expose_secret().is_empty()
                || r.expose_secret().len() > 16384
                || r.expose_secret().chars().any(char::is_control)
        }) {
            return Err(OAuthError::Storage);
        }
        if value.client_secret.as_ref().is_some_and(|s| {
            s.expose_secret().is_empty()
                || s.expose_secret().len() > 4096
                || s.expose_secret()
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control())
        }) {
            return Err(OAuthError::Storage);
        }
        Ok(Self {
            access_token: SecretValue::new(String::new()),
            refresh_token: value.refresh_token,
            expires_at: 0,
            scopes: value.scopes,
            target: value.target,
            client_secret: value.client_secret,
        })
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

const REJECTION_REFRESH_COOLDOWN: Duration = Duration::from_secs(30);

struct InFlightSlot {
    owner: Arc<TokenManager>,
    target: TokenTarget,
}
impl Drop for InFlightSlot {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.owner.in_flight.lock() {
            slot.remove(&self.target);
        }
    }
}

type RefreshFuture = futures_util::future::Shared<
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<SecretValue, OAuthError>> + Send>>,
>;
/// One manager per account/registration. The async mutex coalesces refreshes;
/// rotated refresh credentials are persisted before any new access token escapes.
pub(crate) struct TokenManager {
    registration: ProviderRegistration,
    provider: Option<&'static dyn OAuthProvider>,
    store: Arc<dyn SecretStore>,
    key: String,
    tokens: tokio::sync::Mutex<Option<TokenSet>>,
    cached: std::sync::RwLock<std::collections::HashMap<TokenTarget, TokenSet>>,
    invalidated: Arc<std::sync::atomic::AtomicBool>,
    active_refreshes: std::sync::atomic::AtomicUsize,
    drained: tokio::sync::Notify,
    in_flight: std::sync::Mutex<std::collections::HashMap<TokenTarget, RefreshFuture>>,
    reauthorization: std::sync::atomic::AtomicBool,
    pending_persistence: std::sync::atomic::AtomicBool,
    admission_closed: std::sync::atomic::AtomicBool,
    last_rejection_refresh: std::sync::Mutex<Option<Instant>>,
}
impl std::fmt::Debug for TokenManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TokenManager([REDACTED])")
    }
}
impl TokenManager {
    pub(crate) fn new(
        registration: ProviderRegistration,
        store: Arc<dyn SecretStore>,
        key: String,
    ) -> Result<Self, OAuthError> {
        registration.validate()?;
        Ok(Self {
            registration,
            provider: None,
            store,
            key,
            tokens: tokio::sync::Mutex::new(None),
            cached: std::sync::RwLock::new(std::collections::HashMap::new()),
            invalidated: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            active_refreshes: std::sync::atomic::AtomicUsize::new(0),
            drained: tokio::sync::Notify::new(),
            in_flight: std::sync::Mutex::new(std::collections::HashMap::new()),
            reauthorization: std::sync::atomic::AtomicBool::new(false),
            pending_persistence: std::sync::atomic::AtomicBool::new(false),
            admission_closed: std::sync::atomic::AtomicBool::new(false),
            last_rejection_refresh: std::sync::Mutex::new(None),
        })
    }
    /// The reviewed provider entry whose rejection hook applies to this grant.
    pub(crate) fn with_provider(mut self, provider: Option<&'static dyn OAuthProvider>) -> Self {
        self.provider = provider;
        self
    }
    pub(crate) fn classify_rejection(
        &self,
        rejection: &MailRejection<'_>,
    ) -> Option<RejectionKind> {
        self.provider?.classify_rejection(rejection)
    }
    /// Restore data already read through the account journal; performs no I/O.
    pub(crate) fn restore(&mut self, tokens: TokenSet) -> Result<(), OAuthError> {
        if let Some(target) = &tokens.target {
            if !self.registration.permits(target)
                || target.scopes.iter().any(|s| !tokens.scopes.contains(s))
            {
                return Err(OAuthError::InvalidResponse);
            }
            self.cached
                .get_mut()
                .map_err(|_| OAuthError::Storage)?
                .insert(target.clone(), tokens.clone());
        }
        if tokens.refresh_token.is_none()
            || (self.registration.requires_client_secret && tokens.client_secret.is_none())
        {
            self.reauthorization
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        *self.tokens.get_mut() = Some(tokens);
        Ok(())
    }
    pub(crate) fn needs_reauthorization(&self) -> bool {
        self.reauthorization
            .load(std::sync::atomic::Ordering::SeqCst)
    }
    pub(crate) fn invalidate(&self) -> bool {
        let first = !self
            .invalidated
            .swap(true, std::sync::atomic::Ordering::SeqCst);
        // An invalidated grant never issues another bearer; drop the cached
        // copies so retired managers do not keep them in memory.
        if let Ok(mut cached) = self.cached.write() {
            cached.clear();
        }
        // Owned refresh/persistence work rechecks validity under this lock
        // and never reads the grant after invalidation; if it is busy, that
        // work releases it shortly and the manager is dropped once drained.
        if let Ok(mut tokens) = self.tokens.try_lock() {
            *tokens = None;
        }
        first
    }
    /// A mail server rejected `token` although it has not expired locally
    /// (early revocation, rotation or a shorter server-side lifetime). Forget
    /// it so the next resolution refreshes instead of replaying the bearer,
    /// bounded by a short cooldown so repeated transient server rejections do
    /// not storm the token endpoint. Returns whether resolving again may
    /// yield a different token.
    pub(crate) fn reject_access_token(&self, token: &SecretValue) -> bool {
        if !self.is_valid() || self.needs_reauthorization() {
            return false;
        }
        let Ok(mut cached) = self.cached.write() else {
            return false;
        };
        let matches_cached = cached
            .values()
            .any(|tokens| tokens.access_token.expose_secret() == token.expose_secret());
        if !matches_cached {
            // Already evicted or concurrently replaced with a newer token;
            // another resolution can reuse or fetch that newer token without
            // tripping the rejection-refresh cooldown.
            return true;
        }
        let Ok(mut last) = self.last_rejection_refresh.lock() else {
            return false;
        };
        let now = Instant::now();
        if last.is_some_and(|prev| now.saturating_duration_since(prev) < REJECTION_REFRESH_COOLDOWN)
        {
            return false;
        }
        *last = Some(now);
        cached.retain(|_, tokens| tokens.access_token.expose_secret() != token.expose_secret());
        true
    }
    #[cfg(test)]
    pub(crate) fn clear_rejection_cooldown(&self) {
        if let Ok(mut last) = self.last_rejection_refresh.lock() {
            *last = None;
        }
    }
    pub(crate) fn is_valid(&self) -> bool {
        !self.invalidated.load(std::sync::atomic::Ordering::SeqCst)
    }
    /// Stop new resolutions while allowing already-owned rotation and
    /// persistence work to finish. Serialized with refresh registration.
    pub(crate) fn close_admission(&self) -> Result<(), OAuthError> {
        let _slot = self.in_flight.lock().map_err(|_| OAuthError::Storage)?;
        self.admission_closed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
    /// Whether every owned refresh has finished network and secret-store work.
    pub(crate) fn is_drained(&self) -> bool {
        self.active_refreshes
            .load(std::sync::atomic::Ordering::SeqCst)
            == 0
    }
    pub(crate) async fn drain(&self) {
        loop {
            let notified = self.drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self
                .active_refreshes
                .load(std::sync::atomic::Ordering::SeqCst)
                == 0
            {
                return;
            }
            notified.await;
        }
    }
    /// Closing the host must not discard a rotation retained after a temporary
    /// keychain failure. Admission is already closed; retry only persistence,
    /// never the token endpoint. Bound retries after explicit write failures; never
    /// abandon an already-running SecretStore write.
    pub(crate) async fn settle_persistence(self: &Arc<Self>) -> Result<(), OAuthError> {
        self.close_admission()?;
        self.drain().await;
        if !self
            .pending_persistence
            .load(std::sync::atomic::Ordering::SeqCst)
            || !self.is_valid()
        {
            return Ok(());
        }
        struct OwnedWrite(Arc<TokenManager>);
        impl Drop for OwnedWrite {
            fn drop(&mut self) {
                self.0
                    .active_refreshes
                    .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                self.0.drained.notify_waiters();
            }
        }
        // Register ownership before spawning: even an unpolled task is counted,
        // and its captured guard retires ownership if that task is dropped.
        self.active_refreshes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let guard = OwnedWrite(self.clone());
        let owner = self.clone();
        tokio::spawn(async move {
            let _owned = guard;
            owner.settle_persistence_owned().await
        })
        .await
        .map_err(|_| OAuthError::Storage)?
    }
    async fn settle_persistence_owned(&self) -> Result<(), OAuthError> {
        for attempt in 0..3 {
            if !self.is_valid()
                || !self
                    .pending_persistence
                    .load(std::sync::atomic::Ordering::SeqCst)
            {
                return Ok(());
            }
            let secret = {
                self.tokens
                    .lock()
                    .await
                    .as_ref()
                    .and_then(|tokens| tokens.encode_secret().ok())
            };
            if let Some(secret) = secret
                && self.persist(secret).await.is_ok()
            {
                self.pending_persistence
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                return Ok(());
            }
            if attempt < 2 {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
        Err(OAuthError::Storage)
    }
    async fn persist(&self, secret: SecretValue) -> Result<(), OAuthError> {
        let store = self.store.clone();
        let key = self.key.clone();
        let invalidated = self.invalidated.clone();
        tokio::task::spawn_blocking(move || {
            if invalidated.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(OAuthError::ReauthenticationRequired);
            }
            store.set(&key, &secret).map_err(|_| OAuthError::Storage)?;
            // Grant keys are unique and never reused for reauthorization.
            if invalidated.load(std::sync::atomic::Ordering::SeqCst) {
                store.delete(&key).map_err(|_| OAuthError::Storage)?;
                return Err(OAuthError::ReauthenticationRequired);
            }
            Ok(())
        })
        .await
        .map_err(|_| OAuthError::Storage)?
    }
    pub(crate) fn cached_token(&self) -> Option<SecretValue> {
        if !self.is_valid() || self.needs_reauthorization() {
            return None;
        }
        self.cached
            .read()
            .ok()?
            .get(&self.registration.default_target())
            .filter(|t| t.expires_at > now().saturating_add(60))
            .map(|t| t.access_token.clone())
    }
    pub(crate) async fn access_token(
        self: &Arc<Self>,
        route: &NetRoute,
    ) -> Result<SecretValue, OAuthError> {
        self.access_token_for(self.registration.default_target(), route)
            .await
    }
    pub(crate) async fn access_token_for(
        self: &Arc<Self>,
        target: TokenTarget,
        route: &NetRoute,
    ) -> Result<SecretValue, OAuthError> {
        let target = TokenTarget::new(target.resource, target.scopes);
        if !self.registration.permits(&target) {
            return Err(OAuthError::InvalidRegistration);
        }
        if !self.is_valid() || self.needs_reauthorization() {
            return Err(OAuthError::ReauthenticationRequired);
        }
        use futures_util::FutureExt;
        let future = {
            let mut slot = self.in_flight.lock().map_err(|_| OAuthError::Storage)?;
            if self
                .admission_closed
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return Err(OAuthError::Network);
            }
            if target == self.registration.default_target()
                && let Some(token) = self.cached_token()
            {
                return Ok(token);
            }
            if let Some(future) = slot.get(&target) {
                future.clone()
            } else {
                let owned = Arc::clone(self);
                let route = route.clone();
                let requested_target = target.clone();
                let future: RefreshFuture = (Box::pin(async move {
                    let in_flight = InFlightSlot {
                        owner: Arc::clone(&owned),
                        target: requested_target.clone(),
                    };
                    let result = owned.refresh_owned(&route, requested_target).await;
                    if matches!(
                        result,
                        Err(OAuthError::ReauthenticationRequired | OAuthError::AuthorizationDenied)
                    ) {
                        owned
                            .reauthorization
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    drop(in_flight);
                    result
                })
                    as std::pin::Pin<
                        Box<
                            dyn std::future::Future<Output = Result<SecretValue, OAuthError>>
                                + Send,
                        >,
                    >)
                    .shared();
                slot.insert(target.clone(), future.clone());
                self.active_refreshes
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let task_future = future.clone();
                let owner = Arc::clone(self);
                tokio::spawn(async move {
                    let _ = task_future.await;
                    owner
                        .active_refreshes
                        .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    owner.drained.notify_waiters();
                });
                future
            }
        };
        let result = future.await;
        if matches!(
            result,
            Err(OAuthError::ReauthenticationRequired | OAuthError::AuthorizationDenied)
        ) {
            self.reauthorization
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        if !self.is_valid() && !matches!(result, Err(OAuthError::Storage)) {
            return Err(OAuthError::ReauthenticationRequired);
        }
        result
    }
    async fn refresh_owned(
        &self,
        route: &NetRoute,
        target: TokenTarget,
    ) -> Result<SecretValue, OAuthError> {
        let mut guard = self.tokens.lock().await;
        if !self.is_valid() || self.needs_reauthorization() {
            return Err(OAuthError::ReauthenticationRequired);
        }
        if self
            .pending_persistence
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            let tokens = guard.as_ref().ok_or(OAuthError::Storage)?;
            self.persist(tokens.encode_secret()?).await?;
            self.pending_persistence
                .store(false, std::sync::atomic::Ordering::SeqCst);
            if let Some(token_target) = &tokens.target {
                self.cached
                    .write()
                    .map_err(|_| OAuthError::Storage)?
                    .insert(token_target.clone(), tokens.clone());
            }
        }
        if let Some(tokens) = self
            .cached
            .read()
            .map_err(|_| OAuthError::Storage)?
            .get(&target)
            .filter(|t| t.expires_at > now().saturating_add(60))
        {
            return Ok(tokens.access_token.clone());
        }
        if guard.is_none() {
            let store = self.store.clone();
            let key = self.key.clone();
            let stored = tokio::task::spawn_blocking(move || store.get(&key))
                .await
                .map_err(|_| OAuthError::Storage)?
                .map_err(|_| OAuthError::Storage)?
                .ok_or(OAuthError::ReauthenticationRequired)?;
            let tokens = TokenSet::decode_secret(&stored)?;
            *guard = Some(tokens);
        }
        let refresh = guard
            .as_ref()
            .and_then(|t| t.refresh_token.clone())
            .ok_or(OAuthError::ReauthenticationRequired)?;
        let client_secret = guard.as_ref().and_then(|t| t.client_secret.clone());
        if self.registration.requires_client_secret && client_secret.is_none() {
            self.reauthorization
                .store(true, std::sync::atomic::Ordering::SeqCst);
            return Err(OAuthError::ReauthenticationRequired);
        }
        let body = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            if let Some(resource) = &target.resource {
                form.append_pair("resource", resource);
            }
            if !self.registration.omit_refresh_scope || target != self.registration.default_target()
            {
                form.append_pair("scope", &target.scopes.join(" "));
            }
            if self.registration.requires_client_secret
                && let Some(secret) = &client_secret
            {
                form.append_pair("client_secret", secret.expose_secret());
            }
            form.extend_pairs([
                ("grant_type", "refresh_token"),
                ("client_id", &self.registration.client_id),
                ("refresh_token", refresh.expose_secret()),
            ])
            .finish()
        };
        let mut tokens = match transport::exchange(
            route,
            &self.registration.token_endpoint,
            body,
            Some(refresh),
            &target.scopes,
        )
        .await
        {
            Ok(response) => response.tokens,
            Err(OAuthError::ReauthenticationRequired | OAuthError::AuthorizationDenied) => {
                self.reauthorization
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                if let Some(tokens) = guard.as_mut() {
                    tokens.refresh_token = None;
                    tokens.expires_at = 0;
                    self.persist(tokens.encode_secret()?).await?;
                }
                self.cached
                    .write()
                    .map_err(|_| OAuthError::Storage)?
                    .clear();
                return Err(OAuthError::ReauthenticationRequired);
            }
            Err(error) => return Err(error),
        };
        tokens.client_secret = client_secret;
        // Keep an unpublished rotated token in memory if the keychain is
        // temporarily unavailable. A retry persists this exact rotation before
        // requesting another refresh or returning its access token.
        *guard = Some(tokens.clone());
        self.pending_persistence
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.persist(tokens.encode_secret()?).await?;
        self.pending_persistence
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let access = tokens.access_token.clone();
        self.cached
            .write()
            .map_err(|_| OAuthError::Storage)?
            .insert(target, tokens.clone());
        *guard = Some(tokens);
        Ok(access)
    }
}

/// Executes a `grant_type=refresh_token` exchange using the exact form body and
/// scope verification rules that [`TokenManager::refresh_owned`] will use at
/// runtime, returning the ready-to-store [`TokenSet`] and any optional `id_token`.
pub(crate) async fn exchange_refresh_for_registration(
    route: &NetRoute,
    registration: &ProviderRegistration,
    refresh_token: &SecretValue,
    client_secret: Option<SecretValue>,
) -> Result<(TokenSet, Option<SecretValue>), OAuthError> {
    registration.validate()?;
    validate_session_client_secret(registration, &client_secret)?;
    let target = registration.default_target();
    let body = {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        if let Some(resource) = &target.resource {
            form.append_pair("resource", resource);
        }
        if !registration.omit_refresh_scope {
            form.append_pair("scope", &target.scopes.join(" "));
        }
        if registration.requires_client_secret
            && let Some(secret) = &client_secret
        {
            form.append_pair("client_secret", secret.expose_secret());
        }
        form.extend_pairs([
            ("grant_type", "refresh_token"),
            ("client_id", &registration.client_id),
            ("refresh_token", refresh_token.expose_secret()),
        ])
        .finish()
    };
    let mut response = transport::exchange(
        route,
        &registration.token_endpoint,
        body,
        Some(refresh_token.clone()),
        &target.scopes,
    )
    .await?;
    response.tokens.client_secret = client_secret;
    response.tokens.target = Some(target);
    Ok((response.tokens, response.id_token))
}

/// Lifetime assumed when a token response omits `expires_in` is handled in transport.
#[cfg(test)]
mod tests;
