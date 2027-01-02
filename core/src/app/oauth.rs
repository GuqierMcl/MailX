//! Desktop-independent authorization orchestration. Only reviewed registrations
//! and identity adapters can start a session; the caller never supplies URLs.
use super::*;
use crate::accounts::{
    oauth_sessions::SignInState,
    types::{AccountProfileInput, MicrosoftCloud, RouteInput},
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// User-supplied Desktop OAuth 2.0 client credentials for providers that allow
/// bring-your-own OAuth client apps (currently Gmail on desktop).
/// `client_secret` is write-only and never serialized back to callers.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OAuthClientCredentialsInput {
    pub client_id: String,
    #[ts(type = "string")]
    pub client_secret: crate::secrets::SecretValue,
}

/// Desired mail protocol when verifying an imported OAuth refresh token.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OAuthTokenProtocolPreference {
    /// Automatically detect the best supported protocol (ranking by granted
    /// capability and preferring Microsoft Graph on ties).
    #[default]
    Auto,
    Graph,
    ImapSmtp,
}

/// Resolved mail protocol chosen for an imported OAuth token account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ResolvedOAuthMailProtocol {
    Graph,
    ImapSmtp,
}

/// Explicit update policy for an optional OAuth client secret when renewing
/// an imported-token account.
#[derive(Clone, Debug, Default, Deserialize, TS)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum OAuthClientSecretUpdate {
    /// Keep the stored client secret if the existing grant is confidential,
    /// or stay public if the existing grant had no secret.
    #[default]
    Keep,
    /// Explicitly switch to a public client without a client secret.
    Clear,
    /// Use this replacement client secret (switches to confidential client).
    Replace {
        #[ts(type = "string")]
        value: crate::secrets::SecretValue,
    },
}

/// Verifies an existing OAuth refresh token + client ID and holds the verified
/// grant in a ready session for interactive Step 3 naming (`create_oauth_account`).
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyOAuthTokenAccount {
    pub provider_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub cloud: Option<MicrosoftCloud>,
    pub email_address: String,
    pub client_id: String,
    #[ts(type = "string")]
    pub refresh_token: crate::secrets::SecretValue,
    #[serde(default)]
    #[ts(optional, type = "string")]
    pub client_secret: Option<crate::secrets::SecretValue>,
    #[serde(default)]
    pub protocol: OAuthTokenProtocolPreference,
    #[serde(default)]
    #[ts(optional)]
    pub tenant: Option<String>,
    pub route: RouteInput,
}

/// Sanitized result of verifying an imported OAuth refresh token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OAuthTokenVerificationResult {
    pub session_id: String,
    pub email_address: String,
    pub provider_id: String,
    pub protocol: ResolvedOAuthMailProtocol,
    pub can_write: bool,
    pub can_send: bool,
}

/// Verifies and creates an imported OAuth token account in one idempotent call
/// (used by batch import so it never collides with interactive session caps).
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateOAuthTokenAccountRequest {
    pub request_id: String,
    pub provider_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub cloud: Option<MicrosoftCloud>,
    pub email_address: String,
    pub client_id: String,
    #[ts(type = "string")]
    pub refresh_token: crate::secrets::SecretValue,
    #[serde(default)]
    #[ts(optional, type = "string")]
    pub client_secret: Option<crate::secrets::SecretValue>,
    #[serde(default)]
    pub protocol: OAuthTokenProtocolPreference,
    #[serde(default)]
    #[ts(optional)]
    pub tenant: Option<String>,
    pub route: RouteInput,
    pub profile: AccountProfileInput,
}

/// Result of creating or renewing an imported OAuth token account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CreatedOAuthTokenAccount {
    pub account: Account,
    pub protocol: ResolvedOAuthMailProtocol,
    pub can_write: bool,
    pub can_send: bool,
}

/// Renews an existing imported-token OAuth account in place.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReauthorizeOAuthTokenAccount {
    pub account_id: String,
    #[ts(type = "number")]
    pub expected_revision: u32,
    pub client_id: String,
    #[ts(type = "string")]
    pub refresh_token: crate::secrets::SecretValue,
    #[serde(default)]
    pub client_secret: OAuthClientSecretUpdate,
    #[serde(default)]
    #[ts(optional)]
    pub tenant: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub cloud: Option<MicrosoftCloud>,
}

/// Starts browser sign-in for a new account. There is no address yet: it is
/// learned from the sign-in and confirmed against the mail server. Servers and
/// login names come from the reviewed provider entry, never from the caller.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BeginOAuthAccount {
    pub provider_id: String,
    /// How MailX reaches the provider; also the new account's route.
    pub route: RouteInput,
    /// Optional user-supplied Desktop OAuth client credentials (Gmail only).
    #[serde(default)]
    #[ts(optional)]
    pub custom_client: Option<OAuthClientCredentialsInput>,
    /// Optional cloud environment selector (`global` default vs `china21Vianet` for `microsoft-work`).
    #[serde(default)]
    #[ts(optional)]
    pub cloud: Option<MicrosoftCloud>,
    /// Optional user/admin-supplied 21Vianet Entra Application (client) ID (`microsoft-work` + `china21Vianet`).
    #[serde(default)]
    #[ts(optional)]
    pub client_id: Option<String>,
    /// Optional 21Vianet Entra tenant UUID or domain (`microsoft-work` + `china21Vianet`; defaults to `organizations`).
    #[serde(default)]
    #[ts(optional)]
    pub tenant: Option<String>,
    /// Optional client secret for confidential 21Vianet Entra clients (`microsoft-work` + `china21Vianet`).
    #[serde(default)]
    #[ts(optional, type = "string")]
    pub client_secret: Option<crate::secrets::SecretValue>,
}
/// An address typed by the user after sign-in. It counts only once the mail
/// server opens that mailbox with the session's own token.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfirmOAuthMailbox {
    pub session_id: String,
    pub email_address: String,
}
/// Creates the account from a signed-in session. Only the profile comes from
/// the page; the address, servers, login names and route come from the session.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateOAuthAccount {
    pub session_id: String,
    pub request_id: String,
    pub profile: AccountProfileInput,
}
/// What the page learns once the browser has returned or an address was tried.
#[derive(Clone, Debug, Serialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OAuthSignInResult {
    /// The mail server opened this mailbox with the new sign-in.
    Verified { email_address: String },
    /// No usable mailbox yet; ask for the address. `suggestion` is the address
    /// the sign-in offered, if any, which the mail server did not accept.
    NeedsMailbox { suggestion: Option<String> },
}
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BeginOAuthReauthorization {
    pub provider_id: String,
    pub account_id: String,
    #[ts(type = "number")]
    pub expected_revision: u32,
    /// Optional replacement Desktop OAuth client credentials (Gmail only).
    /// When omitted on the same device, MailX reuses the stored client secret.
    #[serde(default)]
    #[ts(optional)]
    pub custom_client: Option<OAuthClientCredentialsInput>,
    /// Optional replacement 21Vianet Entra Application (client) ID (`ms-cn-byo-v1:*` accounts).
    #[serde(default)]
    #[ts(optional)]
    pub client_id: Option<String>,
    /// Optional replacement 21Vianet Entra tenant UUID or domain (`ms-cn-byo-v1:*` accounts; blank resets to `organizations`).
    #[serde(default)]
    #[ts(optional)]
    pub tenant: Option<String>,
    /// Optional update policy for an optional client secret (`ms-cn-byo-v1:*` accounts).
    #[serde(default)]
    #[ts(optional)]
    pub client_secret: Option<OAuthClientSecretUpdate>,
}
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OAuthSessionRequest {
    pub session_id: String,
}
#[derive(Clone, Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OAuthSessionHandle {
    pub session_id: String,
}
/// Trusted host-only result. The authorization URL contains transient state;
/// it must be opened directly by the host and never logged or persisted.
pub struct OAuthBrowserAuthorization {
    pub session_id: String,
    pub authorization_url: String,
}
/// OAuth 2.0 Device Authorization Grant prompt for remote hosted Web sign-in.
pub struct OAuthDeviceAuthorization {
    pub session_id: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub user_code: String,
    pub expires_in_secs: u64,
    pub interval_secs: u64,
}
fn error(error: crate::auth::OAuthError) -> AppError {
    use crate::auth::OAuthError;
    AppError::new(match error {
        OAuthError::UnsupportedProvider => ErrorCode::Unsupported,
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
        OAuthError::InvalidRegistration => ErrorCode::Unsupported,
        OAuthError::Random => ErrorCode::Internal,
    })
}
fn finish_diagnostic_stage<T>(
    result: &Result<T, AppError>,
) -> crate::diagnostics::OAuthDiagnosticStage {
    match result.as_ref().err().map(|err| err.code) {
        Some(
            ErrorCode::OAuthMailboxRefused
            | ErrorCode::OAuthMailboxNetwork
            | ErrorCode::OAuthMailboxProxy
            | ErrorCode::OAuthMailboxTls
            | ErrorCode::OAuthMailboxTimeout,
        ) => crate::diagnostics::OAuthDiagnosticStage::InitialMailboxProof,
        _ => crate::diagnostics::OAuthDiagnosticStage::Finish,
    }
}

/// Upper bound for quit-time OAuth settlement, after the host has committed
/// to exiting. Persistence retries take a few seconds at most when healthy.
const OAUTH_SETTLE_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

impl From<SignInState> for OAuthSignInResult {
    fn from(state: SignInState) -> Self {
        match state {
            SignInState::Verified(email_address) => Self::Verified { email_address },
            SignInState::NeedsMailbox(suggestion) => Self::NeedsMailbox { suggestion },
        }
    }
}

struct ResolvedOAuthProvider {
    registration: crate::auth::ProviderRegistration,
    client_secret: Option<crate::secrets::SecretValue>,
    verifier: Arc<dyn crate::auth::IdentityVerifier>,
}

struct ResolvedReauthorizeProvider {
    request: CreateAccountRequest,
    route: crate::net::NetRoute,
    provider: ResolvedOAuthProvider,
}

impl MailxCore {
    fn record_oauth_failure(
        &self,
        stage: crate::diagnostics::OAuthDiagnosticStage,
        code: ErrorCode,
    ) {
        if let Some(sink) = self.events.diagnostics() {
            sink(crate::diagnostics::DiagnosticEvent::OAuthSignInFailure { stage, code });
        }
    }
    fn record_oauth_result<T>(
        &self,
        stage: crate::diagnostics::OAuthDiagnosticStage,
        result: Result<T, AppError>,
    ) -> Result<T, AppError> {
        if let Err(ref failure) = result {
            self.record_oauth_failure(stage, failure.code);
        }
        result
    }
    fn record_sign_in_state(&self, result: &OAuthSignInResult) {
        if matches!(
            result,
            OAuthSignInResult::NeedsMailbox {
                suggestion: Some(_)
            }
        ) {
            self.record_oauth_failure(
                crate::diagnostics::OAuthDiagnosticStage::InitialMailboxProof,
                ErrorCode::OAuthMailboxRefused,
            );
        }
    }
    fn resolve_begin_oauth_provider(
        input: &BeginOAuthAccount,
        allow_gmail_custom: bool,
    ) -> Result<ResolvedOAuthProvider, AppError> {
        let effective_cloud = input.cloud.unwrap_or_default();
        if crate::providers::oauth::is_custom_client_provider(&input.provider_id) {
            if !allow_gmail_custom {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            if effective_cloud != MicrosoftCloud::Global {
                return Err(AppError::validation("cloud"));
            }
            if input.client_id.is_some() {
                return Err(AppError::validation("clientId"));
            }
            if input.tenant.is_some() {
                return Err(AppError::validation("tenant"));
            }
            if input.client_secret.is_some() {
                return Err(AppError::validation("clientSecret"));
            }
            let custom = input
                .custom_client
                .as_ref()
                .ok_or_else(|| AppError::validation("customClient.clientId"))?;
            let client_id = crate::providers::gmail::validate_client_id(&custom.client_id)
                .map_err(|_| AppError::validation("customClient.clientId"))?;
            let client_secret =
                crate::providers::gmail::validate_client_secret(&custom.client_secret)
                    .map_err(|_| AppError::validation("customClient.clientSecret"))?;
            let registration =
                crate::providers::gmail::custom_registration(&client_id).map_err(error)?;
            return Ok(ResolvedOAuthProvider {
                registration,
                client_secret: Some(client_secret),
                verifier: crate::providers::gmail::identity_verifier(),
            });
        }

        let provider = crate::providers::oauth::lookup(&input.provider_id).map_err(error)?;
        if input.custom_client.is_some() {
            if !allow_gmail_custom {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            return Err(AppError::validation("customClient"));
        }

        if effective_cloud == MicrosoftCloud::China21Vianet {
            if input.provider_id != "microsoft-work" {
                return Err(AppError::validation("cloud"));
            }
            let raw_client_id = input
                .client_id
                .as_deref()
                .ok_or_else(|| AppError::validation("clientId"))?;
            let client_id =
                crate::providers::microsoft::token_import::validate_client_id(raw_client_id)
                    .map_err(|_| AppError::validation("clientId"))?;
            let authority =
                crate::providers::microsoft::validate_china_authority(input.tenant.as_deref())
                    .map_err(|_| AppError::validation("tenant"))?;
            let client_secret =
                crate::providers::microsoft::token_import::validate_optional_client_secret(
                    input.client_secret.as_ref(),
                )
                .map_err(|_| AppError::validation("clientSecret"))?;
            let registration = crate::providers::microsoft::china_byo_graph_registration(
                &client_id,
                Some(&authority),
                client_secret.is_some(),
            )
            .map_err(error)?;
            return Ok(ResolvedOAuthProvider {
                registration,
                client_secret,
                verifier: crate::providers::microsoft::china_graph_identity_verifier(),
            });
        }

        if input.client_id.is_some() {
            return Err(AppError::validation("clientId"));
        }
        if input.tenant.is_some() {
            return Err(AppError::validation("tenant"));
        }
        if input.client_secret.is_some() {
            return Err(AppError::validation("clientSecret"));
        }
        Ok(ResolvedOAuthProvider {
            registration: provider.registration().clone(),
            client_secret: None,
            verifier: provider.identity_verifier(),
        })
    }

    async fn resolve_reauthorize_oauth_provider(
        &self,
        input: &BeginOAuthReauthorization,
        allow_gmail_custom: bool,
    ) -> Result<ResolvedReauthorizeProvider, AppError> {
        if crate::providers::oauth::is_custom_client_provider(&input.provider_id) {
            if !allow_gmail_custom {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            if input.client_id.is_some() {
                return Err(AppError::validation("clientId"));
            }
            if input.tenant.is_some() {
                return Err(AppError::validation("tenant"));
            }
            if input.client_secret.is_some() {
                return Err(AppError::validation("clientSecret"));
            }
            let (request, route, old_binding, stored_client_secret) = self
                .prepare_reauth(
                    &input.account_id,
                    input.expected_revision,
                    &input.provider_id,
                )
                .await?;
            let (client_id, client_secret) = if let Some(custom) = &input.custom_client {
                let client_id = crate::providers::gmail::validate_client_id(&custom.client_id)
                    .map_err(|_| AppError::validation("customClient.clientId"))?;
                let client_secret =
                    crate::providers::gmail::validate_client_secret(&custom.client_secret)
                        .map_err(|_| AppError::validation("customClient.clientSecret"))?;
                (client_id, client_secret)
            } else {
                let secret =
                    stored_client_secret.ok_or_else(|| AppError::new(ErrorCode::SecretMissing))?;
                (old_binding.client_id, secret)
            };
            let registration =
                crate::providers::gmail::custom_registration(&client_id).map_err(error)?;
            return Ok(ResolvedReauthorizeProvider {
                request,
                route,
                provider: ResolvedOAuthProvider {
                    registration,
                    client_secret: Some(client_secret),
                    verifier: crate::providers::gmail::identity_verifier(),
                },
            });
        }

        let _ = crate::providers::oauth::lookup(&input.provider_id).map_err(error)?;
        if input.custom_client.is_some() {
            if !allow_gmail_custom {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            return Err(AppError::validation("customClient"));
        }

        let (request, route, old_binding, stored_client_secret) = self
            .prepare_reauth(
                &input.account_id,
                input.expected_revision,
                &input.provider_id,
            )
            .await?;

        if let Some(parsed_china) = crate::providers::microsoft::parse_china_byo_registration_id(
            &input.provider_id,
            &old_binding.client_registration_id,
        ) {
            let client_id = match input.client_id.as_deref() {
                Some(raw) => crate::providers::microsoft::token_import::validate_client_id(raw)
                    .map_err(|_| AppError::validation("clientId"))?,
                None => old_binding.client_id,
            };
            let authority = match input.tenant.as_deref() {
                Some(raw) => crate::providers::microsoft::validate_china_authority(Some(raw))
                    .map_err(|_| AppError::validation("tenant"))?,
                None => parsed_china.authority,
            };
            let effective_secret = match input.client_secret.as_ref() {
                None | Some(OAuthClientSecretUpdate::Keep) => {
                    if parsed_china.requires_client_secret {
                        let secret = stored_client_secret
                            .ok_or_else(|| AppError::new(ErrorCode::SecretMissing))?;
                        Some(secret)
                    } else {
                        None
                    }
                }
                Some(OAuthClientSecretUpdate::Clear) => None,
                Some(OAuthClientSecretUpdate::Replace { value }) => {
                    let validated =
                        crate::providers::microsoft::token_import::validate_optional_client_secret(
                            Some(value),
                        )
                        .map_err(|_| AppError::validation("clientSecret"))?
                        .ok_or_else(|| AppError::validation("clientSecret"))?;
                    Some(validated)
                }
            };
            let registration = crate::providers::microsoft::china_byo_graph_registration(
                &client_id,
                Some(&authority),
                effective_secret.is_some(),
            )
            .map_err(error)?;
            return Ok(ResolvedReauthorizeProvider {
                request,
                route,
                provider: ResolvedOAuthProvider {
                    registration,
                    client_secret: effective_secret,
                    verifier: crate::providers::microsoft::china_graph_identity_verifier(),
                },
            });
        }

        if input.client_id.is_some() {
            return Err(AppError::validation("clientId"));
        }
        if input.tenant.is_some() {
            return Err(AppError::validation("tenant"));
        }
        if input.client_secret.is_some() {
            return Err(AppError::validation("clientSecret"));
        }
        let registration_id = match &request.config.authentication {
            crate::accounts::types::AuthenticationInput::OAuth2 { configuration } => {
                configuration.client_registration_id.as_str()
            }
            _ => return Err(AppError::new(ErrorCode::Unsupported)),
        };
        let provider =
            crate::providers::oauth::lookup_registration(&input.provider_id, registration_id)
                .map_err(error)?;
        Ok(ResolvedReauthorizeProvider {
            request,
            route,
            provider: ResolvedOAuthProvider {
                registration: provider.registration().clone(),
                client_secret: None,
                verifier: provider.identity_verifier(),
            },
        })
    }

    pub async fn begin_oauth_account(
        &self,
        input: BeginOAuthAccount,
    ) -> Result<OAuthBrowserAuthorization, AppError> {
        let result = async {
            // Lookup precedes validation, proxy credential access and loopback bind.
            let ResolvedOAuthProvider {
                registration,
                client_secret,
                verifier,
            } = Self::resolve_begin_oauth_provider(&input, true)?;
            // The route is checked and resolved before the listener binds; a proxy
            // that fails never falls back to a direct connection.
            let default_route = if matches!(input.route, crate::RouteInput::Inherit) {
                self.resolve_default_net_route(false)?
            } else {
                crate::net::NetRoute::default()
            };
            let route = crate::accounts::oauth::authorization_route(&input.route, default_route)?;
            let start = self
                .oauth_sessions
                .begin_with_secret(registration, verifier, client_secret, route, input.route)
                .await
                .map_err(error)?;
            Ok(OAuthBrowserAuthorization {
                session_id: start.session_id,
                authorization_url: start.authorization_url,
            })
        }
        .await;
        self.record_oauth_result(crate::diagnostics::OAuthDiagnosticStage::Begin, result)
    }
    pub async fn begin_oauth_account_mobile(
        &self,
        input: BeginOAuthAccount,
    ) -> Result<OAuthBrowserAuthorization, AppError> {
        let result = async {
            let ResolvedOAuthProvider {
                registration,
                client_secret,
                verifier,
            } = Self::resolve_begin_oauth_provider(&input, false)?;
            let default_route = if matches!(input.route, crate::RouteInput::Inherit) {
                self.resolve_default_net_route(false)?
            } else {
                crate::net::NetRoute::default()
            };
            let route = crate::accounts::oauth::authorization_route(&input.route, default_route)?;
            let start = self
                .oauth_sessions
                .begin_mobile_with_secret(registration, verifier, client_secret, route, input.route)
                .await
                .map_err(error)?;
            Ok(OAuthBrowserAuthorization {
                session_id: start.session_id,
                authorization_url: start.authorization_url,
            })
        }
        .await;
        self.record_oauth_result(crate::diagnostics::OAuthDiagnosticStage::Begin, result)
    }
    pub async fn begin_oauth_reauthorization_mobile(
        &self,
        input: BeginOAuthReauthorization,
    ) -> Result<OAuthBrowserAuthorization, AppError> {
        let result = async {
            let ResolvedReauthorizeProvider {
                request,
                route,
                provider:
                    ResolvedOAuthProvider {
                        registration,
                        client_secret,
                        verifier,
                    },
            } = self
                .resolve_reauthorize_oauth_provider(&input, false)
                .await?;
            let start = self
                .oauth_sessions
                .begin_reauthorization_mobile_with_secret(
                    registration,
                    verifier,
                    client_secret,
                    route,
                    request,
                    input.account_id,
                    input.expected_revision,
                )
                .await
                .map_err(error)?;
            Ok(OAuthBrowserAuthorization {
                session_id: start.session_id,
                authorization_url: start.authorization_url,
            })
        }
        .await;
        self.record_oauth_result(
            crate::diagnostics::OAuthDiagnosticStage::ReauthorizeBegin,
            result,
        )
    }
    pub fn deliver_oauth_mobile_callback(
        &self,
        session_id: &str,
        callback_url: &str,
    ) -> Result<(), AppError> {
        self.oauth_sessions
            .deliver_mobile_redirect(session_id, callback_url)
            .map_err(error)
    }
    pub async fn begin_oauth_account_device(
        &self,
        input: BeginOAuthAccount,
    ) -> Result<OAuthDeviceAuthorization, AppError> {
        let result = async {
            let ResolvedOAuthProvider {
                registration,
                client_secret,
                verifier,
            } = Self::resolve_begin_oauth_provider(&input, false)?;
            let default_route = if matches!(input.route, crate::RouteInput::Inherit) {
                self.resolve_default_net_route(false)?
            } else {
                crate::net::NetRoute::default()
            };
            let route = crate::accounts::oauth::authorization_route(&input.route, default_route)?;
            let start = self
                .oauth_sessions
                .begin_device_with_secret(registration, verifier, client_secret, route, input.route)
                .await
                .map_err(error)?;
            Ok(OAuthDeviceAuthorization {
                session_id: start.session_id,
                verification_uri: start.verification_uri,
                verification_uri_complete: start.verification_uri_complete,
                user_code: start.user_code,
                expires_in_secs: start.expires_in_secs,
                interval_secs: start.interval_secs,
            })
        }
        .await;
        self.record_oauth_result(crate::diagnostics::OAuthDiagnosticStage::Begin, result)
    }
    pub async fn begin_oauth_reauthorization_device(
        &self,
        input: BeginOAuthReauthorization,
    ) -> Result<OAuthDeviceAuthorization, AppError> {
        let result = async {
            let ResolvedReauthorizeProvider {
                request,
                route,
                provider:
                    ResolvedOAuthProvider {
                        registration,
                        client_secret,
                        verifier,
                    },
            } = self
                .resolve_reauthorize_oauth_provider(&input, false)
                .await?;
            let start = self
                .oauth_sessions
                .begin_reauthorization_device_with_secret(
                    registration,
                    verifier,
                    client_secret,
                    route,
                    request,
                    input.account_id,
                    input.expected_revision,
                )
                .await
                .map_err(error)?;
            Ok(OAuthDeviceAuthorization {
                session_id: start.session_id,
                verification_uri: start.verification_uri,
                verification_uri_complete: start.verification_uri_complete,
                user_code: start.user_code,
                expires_in_secs: start.expires_in_secs,
                interval_secs: start.interval_secs,
            })
        }
        .await;
        self.record_oauth_result(
            crate::diagnostics::OAuthDiagnosticStage::ReauthorizeBegin,
            result,
        )
    }
    async fn prepare_reauth(
        &self,
        account_id: &str,
        expected_revision: u32,
        expected_provider_id: &str,
    ) -> Result<
        (
            CreateAccountRequest,
            crate::net::NetRoute,
            crate::auth::GrantBinding,
            Option<crate::secrets::SecretValue>,
        ),
        AppError,
    > {
        let service = self.service.clone();
        let account_id = account_id.to_owned();
        let (request, route, binding, stored_client_secret) =
            tokio::task::spawn_blocking(move || {
                crate::accounts::lock_service(&service)
                    .prepare_oauth_reauthorization(&account_id, expected_revision)
            })
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        if request.config.provider_id.as_deref() != Some(expected_provider_id) {
            return Err(AppError::validation("providerId"));
        }
        Ok((request, route, binding, stored_client_secret))
    }
    pub async fn begin_oauth_reauthorization(
        &self,
        input: BeginOAuthReauthorization,
    ) -> Result<OAuthBrowserAuthorization, AppError> {
        let result = async {
            let ResolvedReauthorizeProvider {
                request,
                route,
                provider:
                    ResolvedOAuthProvider {
                        registration,
                        client_secret,
                        verifier,
                    },
            } = self
                .resolve_reauthorize_oauth_provider(&input, true)
                .await?;
            let start = self
                .oauth_sessions
                .begin_reauthorization_with_secret(
                    registration,
                    verifier,
                    client_secret,
                    route,
                    request,
                    input.account_id,
                    input.expected_revision,
                )
                .await
                .map_err(error)?;
            Ok(OAuthBrowserAuthorization {
                session_id: start.session_id,
                authorization_url: start.authorization_url,
            })
        }
        .await;
        self.record_oauth_result(
            crate::diagnostics::OAuthDiagnosticStage::ReauthorizeBegin,
            result,
        )
    }
    /// Called after an irreversible host quit decision, while its async runtime
    /// is still alive. Stop new refresh users, then let owned refresh persistence
    /// settle before the host tears down its runtime. The whole step is bounded:
    /// a hung keychain write or prompt must not keep the app from exiting.
    pub async fn settle_oauth_authorizations(&self) -> Result<(), AppError> {
        tokio::time::timeout(OAUTH_SETTLE_LIMIT, self.settle_oauth_authorizations_inner())
            .await
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?
    }
    async fn settle_oauth_authorizations_inner(&self) -> Result<(), AppError> {
        self.oauth_sessions.shutdown();
        let mut stopped = self.outbox.shutdown();
        stopped.extend(self.sync.shutdown());
        stopped.extend(self.bodies.shutdown());
        stopped.extend(self.previews.shutdown());
        // Abort handles cannot be awaited; poll with a timer instead of
        // spinning so the coordinator thread does not burn a core.
        while stopped.iter().any(|task| !task.is_finished()) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let service = self.service.clone();
        let managers = tokio::task::spawn_blocking(move || {
            Ok::<_, AppError>(crate::accounts::lock_service(&service).oauth_managers_for_shutdown())
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        let settled = futures_util::future::join_all(
            managers.iter().map(|manager| manager.settle_persistence()),
        )
        .await;
        if settled.iter().any(Result::is_err) {
            Err(AppError::new(ErrorCode::StorageUnavailable))
        } else {
            Ok(())
        }
    }
    pub fn cancel_oauth_account(&self, input: OAuthSessionRequest) -> Result<(), AppError> {
        self.oauth_sessions.cancel(&input.session_id).map_err(error)
    }
    /// Waits for the browser. The signed-in session is kept for a while so the
    /// page can ask for an address and create the account.
    pub async fn finish_oauth_account(
        &self,
        input: OAuthSessionRequest,
    ) -> Result<OAuthSignInResult, AppError> {
        let result = self
            .oauth_sessions
            .finish(&input.session_id)
            .await
            .map(Into::into)
            .map_err(error);
        let stage = finish_diagnostic_stage(&result);
        let result = self.record_oauth_result(stage, result);
        if let Ok(ref state) = result {
            self.record_sign_in_state(state);
        }
        result
    }
    pub async fn poll_finish_oauth_account(
        &self,
        input: OAuthSessionRequest,
        max_wait: std::time::Duration,
    ) -> Result<Option<OAuthSignInResult>, AppError> {
        let result = self
            .oauth_sessions
            .poll_finish(&input.session_id, max_wait)
            .await
            .map(|opt| opt.map(Into::into))
            .map_err(error);
        let stage = finish_diagnostic_stage(&result);
        let result = self.record_oauth_result(stage, result);
        if let Ok(Some(ref state)) = result {
            self.record_sign_in_state(state);
        }
        result
    }
    /// Tries a typed address with the session's own token; no second browser trip.
    pub async fn confirm_oauth_mailbox(
        &self,
        input: ConfirmOAuthMailbox,
    ) -> Result<OAuthSignInResult, AppError> {
        let result = self
            .oauth_sessions
            .confirm_mailbox(&input.session_id, &input.email_address)
            .await
            .map(Into::into)
            .map_err(error);
        self.record_oauth_result(
            crate::diagnostics::OAuthDiagnosticStage::ConfirmMailbox,
            result,
        )
    }
    /// Creates the account from a session whose mailbox the mail server accepted.
    pub async fn create_oauth_account(
        &self,
        input: CreateOAuthAccount,
    ) -> Result<Account, AppError> {
        let target = match self.oauth_sessions.begin_create(&input.session_id) {
            Ok(target) => target,
            Err(err) => {
                let app_err = error(err);
                self.record_oauth_failure(
                    crate::diagnostics::OAuthDiagnosticStage::Create,
                    app_err.code,
                );
                return Err(app_err);
            }
        };
        let mailbox = target.authorization.binding.mailbox.clone();
        let request = crate::accounts::oauth::create_request(
            &target.registration,
            &mailbox,
            target.route,
            input.request_id,
            input.profile,
        );
        let service = self.service.clone();
        let created = tokio::task::spawn_blocking(move || {
            crate::accounts::lock_service(&service).create_oauth(
                request,
                target.authorization,
                target.registration,
            )
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal));
        match created {
            Ok(Ok(account)) => {
                self.oauth_sessions.created(&input.session_id);
                if account.offline_window.is_some() {
                    let _ = self
                        .bodies
                        .set_account_offline_window(&account.id, account.offline_window);
                }
                self.sync.restart(&account.id);
                if account.can_send() {
                    self.outbox.start(&account.id);
                } else {
                    self.outbox.stop(&account.id);
                }
                self.bodies.notify_offline(&account.id);
                self.notify_e2ee_dirty(
                    crate::e2ee_sync::model::record_kinds::ACCOUNT,
                    &account.id,
                    false,
                );
                self.notify_e2ee_dirty(
                    crate::e2ee_sync::model::record_kinds::ACCOUNT_OFFLINE,
                    &account.id,
                    false,
                );
                Ok(account)
            }
            Ok(Err(failure)) | Err(failure) => {
                // Nothing was saved, so the user can fix the profile and retry.
                self.oauth_sessions.create_failed(&input.session_id);
                self.record_oauth_failure(
                    crate::diagnostics::OAuthDiagnosticStage::Create,
                    failure.code,
                );
                Err(failure)
            }
        }
    }
    async fn apply_completed_reauthorization(
        &self,
        completed: crate::accounts::oauth_sessions::CompletedReauthorization,
    ) -> Result<Account, AppError> {
        let service = self.service.clone();
        let account = tokio::task::spawn_blocking(move || {
            crate::accounts::lock_service(&service).reauthorize_oauth(
                &completed.account_id,
                completed.expected_revision,
                completed.authorization,
                completed.registration,
            )
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        self.sync.restart(&account.id);
        if account.can_send() {
            self.outbox.start(&account.id);
        } else {
            self.outbox.stop(&account.id);
        }
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::ACCOUNT,
            &account.id,
            false,
        );
        Ok(account)
    }
    /// Verifies an existing OAuth refresh token + client ID and holds the
    /// verified grant in a ready session for interactive Step 3 creation.
    pub async fn verify_oauth_token_account(
        &self,
        input: VerifyOAuthTokenAccount,
    ) -> Result<OAuthTokenVerificationResult, AppError> {
        let result = async {
            let default_route = if matches!(input.route, crate::RouteInput::Inherit) {
                self.resolve_default_net_route(false)?
            } else {
                crate::net::NetRoute::default()
            };
            let route = crate::accounts::oauth::authorization_route(&input.route, default_route)?;
            let verified = crate::providers::oauth::verify_imported_token(
                crate::providers::oauth::ImportedTokenVerifyInput {
                    cloud: input.cloud.unwrap_or_default(),
                    provider_id: &input.provider_id,
                    email_address: &input.email_address,
                    client_id: &input.client_id,
                    refresh_token: &input.refresh_token,
                    client_secret: input.client_secret.as_ref(),
                    protocol: input.protocol,
                    tenant: input.tenant.as_deref(),
                    preferred_authority: None,
                    route: &route,
                    allow_provider_adaptation: true,
                },
            )
            .await?;
            let email_address = verified.authorization.binding.mailbox.clone();
            let provider_id = verified.registration.id.clone();
            let session_id = self
                .oauth_sessions
                .insert_verified_ready(
                    verified.registration,
                    verified.authorization,
                    route,
                    input.route,
                )
                .map_err(error)?;
            Ok(OAuthTokenVerificationResult {
                session_id,
                email_address,
                provider_id,
                protocol: verified.protocol,
                can_write: verified.can_write,
                can_send: verified.can_send,
            })
        }
        .await;
        self.record_oauth_result(
            crate::diagnostics::OAuthDiagnosticStage::TokenVerify,
            result,
        )
    }

    /// Verifies and creates an imported OAuth token account in one idempotent
    /// call (used by batch import).
    pub async fn create_oauth_token_account(
        &self,
        input: CreateOAuthTokenAccountRequest,
    ) -> Result<CreatedOAuthTokenAccount, AppError> {
        let result = async {
            // Check request_id replay/tombstone before touching the network.
            {
                let service = self.service.clone();
                let req_id = input.request_id.clone();
                let email = input.email_address.clone();
                let replay = tokio::task::spawn_blocking(move || {
                    crate::accounts::lock_service(&service)
                        .check_imported_token_create_replay(&req_id, &email)
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))??;
                if let Some(account) = replay {
                    let protocol = if account.connection.is_graph() {
                        ResolvedOAuthMailProtocol::Graph
                    } else {
                        ResolvedOAuthMailProtocol::ImapSmtp
                    };
                    let (can_write, can_send) = match &account.authentication {
                        crate::AccountAuthenticationSummary::OAuth2(auth) => {
                            (auth.configuration.can_write, auth.configuration.can_send)
                        }
                        _ => (true, account.can_send()),
                    };
                    return Ok(CreatedOAuthTokenAccount {
                        account,
                        protocol,
                        can_write,
                        can_send,
                    });
                }
            }
            let default_route = if matches!(input.route, crate::RouteInput::Inherit) {
                self.resolve_default_net_route(false)?
            } else {
                crate::net::NetRoute::default()
            };
            let route = crate::accounts::oauth::authorization_route(&input.route, default_route)?;
            let verified = crate::providers::oauth::verify_imported_token(
                crate::providers::oauth::ImportedTokenVerifyInput {
                    cloud: input.cloud.unwrap_or_default(),
                    provider_id: &input.provider_id,
                    email_address: &input.email_address,
                    client_id: &input.client_id,
                    refresh_token: &input.refresh_token,
                    client_secret: input.client_secret.as_ref(),
                    protocol: input.protocol,
                    tenant: input.tenant.as_deref(),
                    preferred_authority: None,
                    route: &route,
                    allow_provider_adaptation: true,
                },
            )
            .await?;
            let mailbox = verified.authorization.binding.mailbox.clone();
            let request = crate::accounts::oauth::create_request(
                &verified.registration,
                &mailbox,
                input.route,
                input.request_id,
                input.profile,
            );
            let service = self.service.clone();
            let account = tokio::task::spawn_blocking(move || {
                crate::accounts::lock_service(&service).create_oauth(
                    request,
                    verified.authorization,
                    verified.registration,
                )
            })
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
            if account.offline_window.is_some() {
                let _ = self
                    .bodies
                    .set_account_offline_window(&account.id, account.offline_window);
            }
            self.sync.restart(&account.id);
            if account.can_send() {
                self.outbox.start(&account.id);
            } else {
                self.outbox.stop(&account.id);
            }
            self.bodies.notify_offline(&account.id);
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::ACCOUNT,
                &account.id,
                false,
            );
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::ACCOUNT_OFFLINE,
                &account.id,
                false,
            );
            Ok(CreatedOAuthTokenAccount {
                account,
                protocol: verified.protocol,
                can_write: verified.can_write,
                can_send: verified.can_send,
            })
        }
        .await;
        self.record_oauth_result(
            crate::diagnostics::OAuthDiagnosticStage::TokenCreate,
            result,
        )
    }

    /// Renews an existing imported-token OAuth account in place, preserving
    /// its local cache, folders, rules, and `mailbox_source_id`.
    pub async fn reauthorize_oauth_token_account(
        &self,
        input: ReauthorizeOAuthTokenAccount,
    ) -> Result<CreatedOAuthTokenAccount, AppError> {
        let result = async {
            let service = self.service.clone();
            let account_id = input.account_id.clone();
            let expected_revision = input.expected_revision;
            let (request, route, old_binding, stored_client_secret) =
                tokio::task::spawn_blocking(move || {
                    crate::accounts::lock_service(&service)
                        .prepare_oauth_reauthorization(&account_id, expected_revision)
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))??;
            let old_caps = crate::providers::oauth::grant_capabilities_for(
                &old_binding.provider_id,
                &old_binding.client_registration_id,
            );
            if old_caps.reauthorization
                != crate::accounts::types::OAuthReauthorizationMode::ImportedToken
            {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            let old_requires_secret = crate::providers::oauth::registration_requires_client_secret(
                &old_binding.provider_id,
                &old_binding.client_registration_id,
                &old_binding.client_id,
            );
            let effective_secret = match input.client_secret {
                OAuthClientSecretUpdate::Keep => {
                    if old_requires_secret {
                        let secret = stored_client_secret
                            .ok_or_else(|| AppError::validation("clientSecret"))?;
                        Some(secret)
                    } else {
                        None
                    }
                }
                OAuthClientSecretUpdate::Clear => None,
                OAuthClientSecretUpdate::Replace { value } => Some(value),
            };
            let locked_protocol = if request.config.connection.is_graph() {
                OAuthTokenProtocolPreference::Graph
            } else {
                OAuthTokenProtocolPreference::ImapSmtp
            };
            let saved_cloud = crate::providers::oauth::saved_token_cloud(
                &old_binding.provider_id,
                &old_binding.client_registration_id,
            )
            .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
            if input.cloud.is_some_and(|cloud| cloud != saved_cloud) {
                return Err(AppError::validation("cloud"));
            }
            let saved_authority = crate::providers::oauth::saved_token_authority(
                &old_binding.provider_id,
                &old_binding.client_registration_id,
            );
            let verified = crate::providers::oauth::verify_imported_token(
                crate::providers::oauth::ImportedTokenVerifyInput {
                    cloud: saved_cloud,
                    provider_id: &old_binding.provider_id,
                    email_address: &request.config.email_address,
                    client_id: &input.client_id,
                    refresh_token: &input.refresh_token,
                    client_secret: effective_secret.as_ref(),
                    protocol: locked_protocol,
                    tenant: input.tenant.as_deref(),
                    preferred_authority: saved_authority.as_deref(),
                    route: &route,
                    allow_provider_adaptation: false,
                },
            )
            .await?;
            let service = self.service.clone();
            let account_id = input.account_id.clone();
            let account = tokio::task::spawn_blocking(move || {
                crate::accounts::lock_service(&service).reauthorize_imported_token(
                    &account_id,
                    expected_revision,
                    verified.authorization,
                    verified.registration,
                )
            })
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
            self.sync.restart(&account.id);
            if account.can_send() {
                self.outbox.start(&account.id);
            } else {
                self.outbox.stop(&account.id);
            }
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::ACCOUNT,
                &account.id,
                false,
            );
            Ok(CreatedOAuthTokenAccount {
                account,
                protocol: verified.protocol,
                can_write: verified.can_write,
                can_send: verified.can_send,
            })
        }
        .await;
        self.record_oauth_result(
            crate::diagnostics::OAuthDiagnosticStage::TokenReauthorize,
            result,
        )
    }

    /// Waits for the browser of a reauthorization and saves the renewed grant.
    pub async fn finish_oauth_reauthorization(
        &self,
        input: OAuthSessionRequest,
    ) -> Result<Account, AppError> {
        let result = async {
            let completed = self
                .oauth_sessions
                .finish_reauthorization(&input.session_id)
                .await
                .map_err(error)?;
            self.apply_completed_reauthorization(completed).await
        }
        .await;
        self.record_oauth_result(
            crate::diagnostics::OAuthDiagnosticStage::ReauthorizeFinish,
            result,
        )
    }
    pub async fn poll_finish_oauth_reauthorization(
        &self,
        input: OAuthSessionRequest,
        max_wait: std::time::Duration,
    ) -> Result<Option<Account>, AppError> {
        let result = async {
            let Some(completed) = self
                .oauth_sessions
                .poll_finish_reauthorization(&input.session_id, max_wait)
                .await
                .map_err(error)?
            else {
                return Ok(None);
            };
            self.apply_completed_reauthorization(completed)
                .await
                .map(Some)
        }
        .await;
        self.record_oauth_result(
            crate::diagnostics::OAuthDiagnosticStage::ReauthorizeFinish,
            result,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authorization_failures_keep_actionable_sanitized_categories() {
        use crate::auth::OAuthError;
        assert_eq!(error(OAuthError::Network).code, ErrorCode::OAuthNetwork);
        assert_eq!(error(OAuthError::Proxy).code, ErrorCode::OAuthProxy);
        assert_eq!(error(OAuthError::Timeout).code, ErrorCode::OAuthTimeout);
        assert_eq!(
            error(OAuthError::AuthorizationDenied).code,
            ErrorCode::OAuthAuthorizationDenied
        );
        assert_eq!(
            error(OAuthError::ExpiredSession).code,
            ErrorCode::OAuthSessionExpired
        );
        assert_eq!(
            error(OAuthError::ReauthenticationRequired).code,
            ErrorCode::OAuthReauthorizationRequired
        );
        assert_eq!(
            error(OAuthError::InvalidCallback).code,
            ErrorCode::OAuthInvalidResponse
        );
        assert_eq!(
            error(OAuthError::MailboxRefused).code,
            ErrorCode::OAuthMailboxRefused
        );
        assert_eq!(
            error(OAuthError::MailboxNetwork).code,
            ErrorCode::OAuthMailboxNetwork
        );
        assert_eq!(
            error(OAuthError::MailboxProxy).code,
            ErrorCode::OAuthMailboxProxy
        );
        assert_eq!(
            error(OAuthError::MailboxTls).code,
            ErrorCode::OAuthMailboxTls
        );
        assert_eq!(
            error(OAuthError::MailboxTimeout).code,
            ErrorCode::OAuthMailboxTimeout
        );
        assert_eq!(
            finish_diagnostic_stage::<()>(&Err(error(OAuthError::MailboxTls))),
            crate::diagnostics::OAuthDiagnosticStage::InitialMailboxProof
        );
        assert_eq!(
            finish_diagnostic_stage::<()>(&Err(error(OAuthError::MailboxRefused))),
            crate::diagnostics::OAuthDiagnosticStage::InitialMailboxProof
        );
        assert_eq!(
            finish_diagnostic_stage::<()>(&Err(error(OAuthError::Tls))),
            crate::diagnostics::OAuthDiagnosticStage::Finish
        );
        assert_eq!(
            error(OAuthError::UsePersonalEntry).code,
            ErrorCode::OAuthUsePersonalEntry
        );
        assert_eq!(
            error(OAuthError::UseOrganizationEntry).code,
            ErrorCode::OAuthUseOrganizationEntry
        );
    }
    #[tokio::test]
    async fn unknown_provider_begin_and_reauthorization_fail_before_account_access() {
        let directory = tempfile::TempDir::new().unwrap();
        let core = MailxCore::open(
            directory.path(),
            Arc::new(crate::secrets::test_support::MemorySecrets::default()),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        )
        .unwrap();
        let error = match core
            .begin_oauth_account(BeginOAuthAccount {
                provider_id: "https://untrusted.example/authorize".into(),
                route: RouteInput::Direct,
                custom_client: None,
                cloud: None,
                client_id: None,
                tenant: None,
                client_secret: None,
            })
            .await
        {
            Ok(_) => panic!("unexpected OAuth session"),
            Err(error) => error,
        };
        assert_eq!(error.code, ErrorCode::Unsupported);
        let error = match core
            .begin_oauth_reauthorization(BeginOAuthReauthorization {
                provider_id: "unknown".into(),
                account_id: "not-an-account".into(),
                expected_revision: 1,
                custom_client: None,
                client_id: None,
                tenant: None,
                client_secret: None,
            })
            .await
        {
            Ok(_) => panic!("unexpected OAuth session"),
            Err(error) => error,
        };
        assert_eq!(error.code, ErrorCode::Unsupported);
        // Gmail requires valid custom client credentials and rejects device flow.
        let gmail_missing = core
            .begin_oauth_account(BeginOAuthAccount {
                provider_id: "gmail".into(),
                route: RouteInput::Direct,
                custom_client: None,
                cloud: None,
                client_id: None,
                tenant: None,
                client_secret: None,
            })
            .await
            .err()
            .unwrap();
        assert_eq!(gmail_missing.code, ErrorCode::Validation);
        assert_eq!(
            gmail_missing.field.as_deref(),
            Some("customClient.clientId")
        );
        let gmail_device = core
            .begin_oauth_account_device(BeginOAuthAccount {
                provider_id: "gmail".into(),
                route: RouteInput::Direct,
                custom_client: Some(OAuthClientCredentialsInput {
                    client_id: "fixture-abc.apps.googleusercontent.com".into(),
                    client_secret: crate::secrets::SecretValue::new("synthetic-secret".into()),
                }),
                cloud: None,
                client_id: None,
                tenant: None,
                client_secret: None,
            })
            .await
            .err()
            .unwrap();
        assert_eq!(gmail_device.code, ErrorCode::Unsupported);
        let gmail_reauth_device = core
            .begin_oauth_reauthorization_device(BeginOAuthReauthorization {
                provider_id: "gmail".into(),
                account_id: uuid::Uuid::new_v4().to_string(),
                expected_revision: 1,
                custom_client: None,
                client_id: None,
                tenant: None,
                client_secret: None,
            })
            .await
            .err()
            .unwrap();
        assert_eq!(gmail_reauth_device.code, ErrorCode::Unsupported);
        let ms_custom = core
            .begin_oauth_account(BeginOAuthAccount {
                provider_id: "microsoft-personal".into(),
                route: RouteInput::Direct,
                custom_client: Some(OAuthClientCredentialsInput {
                    client_id: "fixture-abc.apps.googleusercontent.com".into(),
                    client_secret: crate::secrets::SecretValue::new("synthetic-secret".into()),
                }),
                cloud: None,
                client_id: None,
                tenant: None,
                client_secret: None,
            })
            .await
            .err()
            .unwrap();
        assert_eq!(ms_custom.code, ErrorCode::Validation);
        assert_eq!(ms_custom.field.as_deref(), Some("customClient"));
        let ms_reauth_custom = core
            .begin_oauth_reauthorization(BeginOAuthReauthorization {
                provider_id: "microsoft-personal".into(),
                account_id: uuid::Uuid::new_v4().to_string(),
                expected_revision: 1,
                custom_client: Some(OAuthClientCredentialsInput {
                    client_id: "fixture-abc.apps.googleusercontent.com".into(),
                    client_secret: crate::secrets::SecretValue::new("synthetic-secret".into()),
                }),
                client_id: None,
                tenant: None,
                client_secret: None,
            })
            .await
            .err()
            .unwrap();
        assert_eq!(ms_reauth_custom.code, ErrorCode::Validation);
        assert_eq!(ms_reauth_custom.field.as_deref(), Some("customClient"));
        assert!(core.accounts().unwrap().list().unwrap().is_empty());
        core.settle_oauth_authorizations().await.unwrap();
    }

    #[tokio::test]
    async fn oauth_failures_emit_sanitized_diagnostic_events() {
        use crate::diagnostics::{DiagnosticEvent, DiagnosticSink, OAuthDiagnosticStage};
        use crate::events::EventSink;

        struct RecordingEvents(Arc<Mutex<Vec<DiagnosticEvent>>>);
        impl EventSink for RecordingEvents {
            fn emit(&self, _: &CoreEvent) {}
            fn diagnostics(&self) -> Option<DiagnosticSink> {
                let recorded = Arc::clone(&self.0);
                Some(Arc::new(move |event| {
                    recorded.lock().unwrap().push(event);
                }))
            }
        }

        let directory = tempfile::TempDir::new().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let core = MailxCore::open(
            directory.path(),
            Arc::new(crate::secrets::test_support::MemorySecrets::default()),
            Handle::current(),
            Arc::new(RecordingEvents(Arc::clone(&recorded))),
        )
        .unwrap();

        let _ = core
            .begin_oauth_account(BeginOAuthAccount {
                provider_id: "https://secret-provider.example/authorize".into(),
                route: RouteInput::Inherit,
                custom_client: None,
                cloud: None,
                client_id: None,
                tenant: None,
                client_secret: None,
            })
            .await;
        let _ = core
            .finish_oauth_account(OAuthSessionRequest {
                session_id: "missing-session-secret".into(),
            })
            .await;
        let _ = core
            .confirm_oauth_mailbox(ConfirmOAuthMailbox {
                session_id: "missing-session-secret".into(),
                email_address: "private-user@outlook.com".into(),
            })
            .await;
        core.record_sign_in_state(&OAuthSignInResult::NeedsMailbox {
            suggestion: Some("private-user@outlook.com".into()),
        });
        core.record_sign_in_state(&OAuthSignInResult::NeedsMailbox { suggestion: None });

        let events = recorded.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                DiagnosticEvent::OAuthSignInFailure {
                    stage: OAuthDiagnosticStage::Begin,
                    code: ErrorCode::Unsupported,
                },
                DiagnosticEvent::OAuthSignInFailure {
                    stage: OAuthDiagnosticStage::Finish,
                    code: ErrorCode::OAuthSessionExpired,
                },
                DiagnosticEvent::OAuthSignInFailure {
                    stage: OAuthDiagnosticStage::ConfirmMailbox,
                    code: ErrorCode::OAuthSessionExpired,
                },
                DiagnosticEvent::OAuthSignInFailure {
                    stage: OAuthDiagnosticStage::InitialMailboxProof,
                    code: ErrorCode::OAuthMailboxRefused,
                },
            ]
        );
        let serialized = serde_json::to_string(&events).unwrap();
        for forbidden in [
            "secret-provider.example",
            "missing-session-secret",
            "private-user@outlook.com",
        ] {
            assert!(!serialized.contains(forbidden), "{serialized}");
        }
        core.settle_oauth_authorizations().await.unwrap();
    }

    #[tokio::test]
    async fn china_21vianet_begin_and_reauthorize_validate_cloud_tenant_and_inherit_saved_client() {
        let directory = tempfile::TempDir::new().unwrap();
        let core = MailxCore::open(
            directory.path(),
            Arc::new(crate::secrets::test_support::MemorySecrets::default()),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        )
        .unwrap();
        let valid_client = "11111111-2222-3333-4444-555555555555";

        // 1. Rejects China21Vianet on `microsoft-personal` and `gmail`.
        for bad_provider in ["microsoft-personal", "gmail"] {
            let err = core
                .begin_oauth_account(BeginOAuthAccount {
                    provider_id: bad_provider.into(),
                    route: RouteInput::Direct,
                    custom_client: None,
                    cloud: Some(MicrosoftCloud::China21Vianet),
                    client_id: Some(valid_client.into()),
                    tenant: None,
                    client_secret: None,
                })
                .await
                .err()
                .unwrap();
            assert_eq!(err.code, ErrorCode::Validation, "{bad_provider}");
            assert_eq!(err.field.as_deref(), Some("cloud"), "{bad_provider}");
        }

        // 2. Rejects missing/invalid client_id and `consumers`/`common` tenant on `microsoft-work` + China21Vianet.
        let missing_id = core
            .begin_oauth_account(BeginOAuthAccount {
                provider_id: "microsoft-work".into(),
                route: RouteInput::Direct,
                custom_client: None,
                cloud: Some(MicrosoftCloud::China21Vianet),
                client_id: None,
                tenant: None,
                client_secret: None,
            })
            .await
            .err()
            .unwrap();
        assert_eq!(missing_id.field.as_deref(), Some("clientId"));

        for bad_tenant in [
            "common",
            "consumers",
            "9188040d-6c67-4c5b-b112-36a304b66dad",
        ] {
            let err = core
                .begin_oauth_account(BeginOAuthAccount {
                    provider_id: "microsoft-work".into(),
                    route: RouteInput::Direct,
                    custom_client: None,
                    cloud: Some(MicrosoftCloud::China21Vianet),
                    client_id: Some(valid_client.into()),
                    tenant: Some(bad_tenant.into()),
                    client_secret: None,
                })
                .await
                .err()
                .unwrap();
            assert_eq!(err.field.as_deref(), Some("tenant"), "{bad_tenant}");
        }

        // 3. Public-client China21Vianet browser PKCE starts cleanly against `login.partner.microsoftonline.cn`.
        let started = core
            .begin_oauth_account(BeginOAuthAccount {
                provider_id: "microsoft-work".into(),
                route: RouteInput::Direct,
                custom_client: None,
                cloud: Some(MicrosoftCloud::China21Vianet),
                client_id: Some(valid_client.into()),
                tenant: Some("contoso.partner.onmschina.cn".into()),
                client_secret: None,
            })
            .await
            .expect("China 21Vianet public-client PKCE should start");
        assert!(
            started
                .authorization_url
                .starts_with("https://login.partner.microsoftonline.cn/contoso.partner.onmschina.cn/oauth2/v2.0/authorize?")
        );
        assert!(
            started
                .authorization_url
                .contains("microsoftgraph.chinacloudapi.cn")
        );
        core.cancel_oauth_account(OAuthSessionRequest {
            session_id: started.session_id,
        })
        .unwrap();

        // 4. Synced Device B public-client China21Vianet account (with ZERO local secrets!) can 1-click reauthorize!
        let china_reg = crate::providers::microsoft::china_byo_graph_registration(
            valid_client,
            Some("contoso.partner.onmschina.cn"),
            false,
        )
        .unwrap();
        let synced_payload = crate::storage::e2ee_sync::SyncedAccountPayload {
            id: uuid::Uuid::new_v4().to_string(),
            display_name: "21Vianet Work".into(),
            color: None,
            sender_name: None,
            use_provider_icon: true,
            icon: None,
            icon_blob_size: None,
            sync_window: None,
            sync_interval: None,
            email_address: "lin@contoso.partner.onmschina.cn".into(),
            provider_id: Some("microsoft-work".into()),
            reply_to: None,
            bcc: vec![],
            connection: crate::accounts::types::MailConnection::Graph {
                backend: crate::accounts::types::GraphBackend::Graph,
            },
            shared_password: true,
            oauth_binding: Some(crate::auth::GrantBinding {
                provider_id: "microsoft-work".into(),
                issuer: "https://login.partner.microsoftonline.cn/11111111-2222-3333-4444-555555555555/v2.0".into(),
                client_registration_id: china_reg.registration_id.clone(),
                client_id: valid_client.into(),
                subject: "11111111-2222-3333-4444-555555555555/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into(),
                mailbox: "lin@contoso.partner.onmschina.cn".into(),
                grant_id: uuid::Uuid::new_v4().to_string(),
                generation: 1,
                resource: None,
                scopes: china_reg.scopes.clone(),
            }),
            route: crate::accounts::types::RouteConfig::Direct,
            has_dangerous_connection: false,
            certificate_pins_synced: true,
        };
        let synced_id = synced_payload.id.clone();
        core.accounts()
            .unwrap()
            .storage_mut()
            .apply_synced_account(&synced_payload, "2027-01-02T00:00:00.000Z")
            .unwrap();
        let loaded = core.get_account(&synced_id).unwrap();
        match &loaded.authentication {
            crate::AccountAuthenticationSummary::OAuth2(auth) => {
                assert_eq!(
                    auth.state,
                    crate::OAuthAuthenticationState::NeedsReauthorization
                );
                assert!(!auth.imap.credential_configured);
                assert_eq!(
                    auth.configuration.custom_client_id.as_deref(),
                    Some(valid_client)
                );
            }
            other => panic!("expected OAuth2 summary, got {other:?}"),
        }

        let reauth_started = core
            .begin_oauth_reauthorization(BeginOAuthReauthorization {
                provider_id: "microsoft-work".into(),
                account_id: synced_id,
                expected_revision: loaded.revision,
                custom_client: None,
                client_id: None,
                tenant: None,
                client_secret: None,
            })
            .await
            .expect("Synced Device B public China 21Vianet account should start 1-click reauth");
        assert!(
            reauth_started
                .authorization_url
                .starts_with("https://login.partner.microsoftonline.cn/contoso.partner.onmschina.cn/oauth2/v2.0/authorize?")
        );
        assert!(
            reauth_started
                .authorization_url
                .contains(&format!("client_id={valid_client}"))
        );
        core.cancel_oauth_account(OAuthSessionRequest {
            session_id: reauth_started.session_id,
        })
        .unwrap();

        core.settle_oauth_authorizations().await.unwrap();
    }
}
