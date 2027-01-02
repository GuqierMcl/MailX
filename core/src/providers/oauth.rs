//! The reviewed OAuth provider list. Provider-specific registrations and
//! identity verifiers are added here and nowhere else; `crate::auth` only
//! defines the neutral flow and the [`OAuthProvider`] trait.
use super::{gmail, microsoft};
use crate::{
    AppError, ErrorCode, OAuthTokenProtocolPreference, ResolvedOAuthMailProtocol,
    accounts::types::{MicrosoftCloud, OAuthReauthorizationMode},
    auth::{OAuthError, OAuthProvider, ProviderRegistration, VerifiedAuthorization},
    net::NetRoute,
    secrets::SecretValue,
};

/// Provider-neutral capability summary derived from a reviewed or custom
/// OAuth client registration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OAuthGrantCapabilities {
    pub(crate) reauthorization: OAuthReauthorizationMode,
    pub(crate) can_send: bool,
    pub(crate) can_write: bool,
    pub(crate) has_custom_client_id: bool,
}

impl Default for OAuthGrantCapabilities {
    fn default() -> Self {
        Self {
            reauthorization: OAuthReauthorizationMode::Browser,
            can_send: true,
            can_write: true,
            has_custom_client_id: false,
        }
    }
}

/// Provider-neutral verified result for an imported OAuth refresh-token grant.
pub(crate) struct VerifiedImportedToken {
    pub(crate) registration: ProviderRegistration,
    pub(crate) authorization: VerifiedAuthorization,
    pub(crate) protocol: ResolvedOAuthMailProtocol,
    pub(crate) can_write: bool,
    pub(crate) can_send: bool,
}

/// Provider-neutral input for verifying an imported OAuth refresh-token grant.
pub(crate) struct ImportedTokenVerifyInput<'a> {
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

/// Active reviewed entries used for new sign-ins. Entries are identified by
/// `registration().id`, which must be unique even when several entries share
/// one client ID.
fn providers() -> Vec<&'static dyn OAuthProvider> {
    microsoft::providers().to_vec()
}

/// Every reviewed entry, including legacy registrations preserved so existing
/// saved accounts continue to refresh tokens and reauthorize.
fn all_providers() -> Vec<&'static dyn OAuthProvider> {
    let mut all = providers();
    all.extend(microsoft::legacy_providers());
    all
}

/// Look up the active provider entry for a new sign-in.
pub(crate) fn lookup(id: &str) -> Result<&'static dyn OAuthProvider, OAuthError> {
    lookup_in(&providers(), id)
}

/// Look up an exact provider + registration pair (active or legacy), used when
/// refreshing tokens, checking policy, E2EE-syncing, or reauthorizing an
/// existing saved account.
pub(crate) fn lookup_registration(
    provider_id: &str,
    registration_id: &str,
) -> Result<&'static dyn OAuthProvider, OAuthError> {
    all_providers()
        .into_iter()
        .find(|provider| {
            let reg = provider.registration();
            reg.id == provider_id && reg.registration_id == registration_id
        })
        .ok_or(OAuthError::UnsupportedProvider)
}

/// Look up any built-in registration (active or legacy) by its unique
/// `registration_id`.
#[cfg(test)]
pub(crate) fn lookup_by_registration_id(
    registration_id: &str,
) -> Result<&'static dyn OAuthProvider, OAuthError> {
    all_providers()
        .into_iter()
        .find(|provider| provider.registration().registration_id == registration_id)
        .ok_or(OAuthError::UnsupportedProvider)
}

/// Whether `provider_id` uses a fixed reviewed browser-OAuth provider policy
/// parameterized by user-supplied Desktop OAuth client credentials (Gmail only).
pub(crate) fn is_custom_client_provider(provider_id: &str) -> bool {
    provider_id == gmail::PROVIDER_ID
}

/// Capability and reauthorization metadata for any persisted OAuth binding.
pub(crate) fn grant_capabilities_for(
    provider_id: &str,
    registration_id: &str,
) -> OAuthGrantCapabilities {
    if provider_id == gmail::PROVIDER_ID
        || microsoft::is_china_byo_registration_id(provider_id, registration_id)
    {
        return OAuthGrantCapabilities {
            reauthorization: OAuthReauthorizationMode::Browser,
            can_send: true,
            can_write: true,
            has_custom_client_id: true,
        };
    }
    if let Some(caps) =
        microsoft::token_import::grant_capabilities_for_token(provider_id, registration_id)
    {
        return caps;
    }
    OAuthGrantCapabilities::default()
}

/// Whether this specific OAuth registration requires a persisted `client_secret`.
pub(crate) fn registration_requires_client_secret(
    provider_id: &str,
    registration_id: &str,
    client_id: &str,
) -> bool {
    if let Ok(reg) = reconstruct_trusted_registration(provider_id, registration_id, client_id) {
        return reg.requires_client_secret;
    }
    is_custom_client_provider(provider_id)
}

/// Whether `reauthorize_*` may rotate `client_id` / `client_registration_id`
/// for this provider and registration pair. Never permits cross-cloud rotation.
pub(crate) fn allows_client_rotation(
    provider_id: &str,
    old_registration_id: &str,
    new_registration_id: &str,
) -> bool {
    if is_custom_client_provider(provider_id) {
        return true;
    }
    if microsoft::is_china_byo_registration_id(provider_id, old_registration_id)
        && microsoft::is_china_byo_registration_id(provider_id, new_registration_id)
    {
        return true;
    }
    let Some(old_token) =
        microsoft::token_import::parse_token_registration_id(provider_id, old_registration_id)
    else {
        return false;
    };
    let Some(new_token) =
        microsoft::token_import::parse_token_registration_id(provider_id, new_registration_id)
    else {
        return false;
    };
    old_token.cloud == new_token.cloud
}

/// Provider hook for classifying protocol-level mail rejections (such as SMTP
/// `535 5.7.139` administrator-disabled policy) for both built-in and
/// token-imported registrations.
pub(crate) fn rejection_provider_for(
    provider_id: &str,
    registration_id: &str,
) -> Option<&'static dyn OAuthProvider> {
    if let Ok(provider) = lookup_registration(provider_id, registration_id) {
        return Some(provider);
    }
    if microsoft::token_import::is_imap_token_registration_id(provider_id, registration_id) {
        return microsoft::legacy_rejection_provider(provider_id);
    }
    None
}

/// Verifies an imported OAuth refresh-token grant through the reviewed
/// provider adapter.
pub(crate) async fn verify_imported_token(
    input: ImportedTokenVerifyInput<'_>,
) -> Result<VerifiedImportedToken, AppError> {
    if microsoft::token_import::is_microsoft_provider_id(input.provider_id) {
        return microsoft::token_import::verify_imported_token(
            microsoft::token_import::VerifyMicrosoftTokenParams {
                cloud: input.cloud,
                provider_id: input.provider_id,
                email_address: input.email_address,
                client_id: input.client_id,
                refresh_token: input.refresh_token,
                client_secret: input.client_secret,
                protocol: input.protocol,
                tenant: input.tenant,
                preferred_authority: input.preferred_authority,
                route: input.route,
                allow_provider_adaptation: input.allow_provider_adaptation,
            },
        )
        .await;
    }
    Err(AppError::new(ErrorCode::Unsupported))
}

/// Extracts the cloud environment from an existing imported-token registration.
pub(crate) fn saved_token_cloud(
    provider_id: &str,
    registration_id: &str,
) -> Option<MicrosoftCloud> {
    microsoft::token_import::parse_token_registration_id(provider_id, registration_id)
        .map(|parsed| parsed.cloud)
}

/// Extracts a custom non-generic authority (e.g., single-tenant GUID or domain)
/// from an existing imported-token registration so renewal tries it automatically
/// when the caller leaves `tenant` blank.
pub(crate) fn saved_token_authority(provider_id: &str, registration_id: &str) -> Option<String> {
    let parsed =
        microsoft::token_import::parse_token_registration_id(provider_id, registration_id)?;
    (!matches!(
        parsed.authority.as_str(),
        "common" | "consumers" | "organizations"
    ))
    .then_some(parsed.authority)
}

/// Reconstructs the reviewed policy registration for an existing OAuth binding
/// (built-in active/legacy entry, Gmail BYO entry, Microsoft 21Vianet BYO entry,
/// or Microsoft imported-token entry).
pub(crate) fn reconstruct_trusted_registration(
    provider_id: &str,
    registration_id: &str,
    client_id: &str,
) -> Result<ProviderRegistration, OAuthError> {
    if provider_id == gmail::PROVIDER_ID {
        let reg = gmail::custom_registration(client_id)?;
        return (reg.registration_id == registration_id)
            .then_some(reg)
            .ok_or(OAuthError::InvalidRegistration);
    }
    if microsoft::is_china_byo_registration_id(provider_id, registration_id) {
        return microsoft::reconstruct_china_byo_registration(
            provider_id,
            registration_id,
            client_id,
        );
    }
    if microsoft::token_import::is_token_registration_id(provider_id, registration_id) {
        return microsoft::token_import::reconstruct_token_registration(
            provider_id,
            registration_id,
            client_id,
        );
    }
    let reg = lookup_registration(provider_id, registration_id)?.registration();
    (reg.client_id == client_id)
        .then(|| reg.clone())
        .ok_or(OAuthError::InvalidRegistration)
}

/// Resolves the authoritative Microsoft Graph base URL for an existing OAuth
/// binding when it belongs to a reviewed Graph registration or carries a
/// verified 21Vianet China Cloud issuer.
pub(crate) fn authoritative_graph_base_url(binding: &crate::auth::GrantBinding) -> Option<String> {
    match reconstruct_trusted_registration(
        &binding.provider_id,
        &binding.client_registration_id,
        &binding.client_id,
    ) {
        Ok(reg) => reg.graph_base_url().map(|u| u.as_str().to_owned()),
        Err(_) => binding
            .issuer
            .to_ascii_lowercase()
            .starts_with("https://login.partner.microsoftonline.cn/")
            .then(|| microsoft::CHINA_GRAPH_BASE_URL.to_owned()),
    }
}

fn lookup_in<'a>(
    providers: &[&'a dyn OAuthProvider],
    id: &str,
) -> Result<&'a dyn OAuthProvider, OAuthError> {
    providers
        .iter()
        .copied()
        .find(|provider| provider.registration().id == id)
        .ok_or(OAuthError::UnsupportedProvider)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_ids_are_unsupported() {
        for id in ["", "unknown", "https://untrusted.example/authorize"] {
            assert!(matches!(lookup(id), Err(OAuthError::UnsupportedProvider)));
        }
    }

    #[test]
    fn the_list_has_the_reviewed_entries_in_order() {
        let ids: Vec<_> = providers()
            .iter()
            .map(|provider| provider.registration().id.clone())
            .collect();
        assert_eq!(ids, ["microsoft-personal", "microsoft-work"]);
        for id in &ids {
            assert_eq!(&lookup(id).unwrap().registration().id, id);
        }
    }

    #[test]
    fn listed_and_legacy_entries_are_unique_and_valid() {
        let mut seen = std::collections::HashSet::new();
        for provider in providers() {
            let registration = provider.registration();
            registration.validate().unwrap();
            assert!(seen.insert(registration.id.clone()));
        }
        let mut registrations = std::collections::HashSet::new();
        for provider in all_providers() {
            let registration = provider.registration();
            registration.validate().unwrap();
            assert!(registrations.insert(registration.registration_id.clone()));
            assert_eq!(
                lookup_registration(&registration.id, &registration.registration_id)
                    .unwrap()
                    .registration()
                    .registration_id,
                registration.registration_id
            );
            assert_eq!(
                lookup_by_registration_id(&registration.registration_id)
                    .unwrap()
                    .registration()
                    .registration_id,
                registration.registration_id
            );
        }
    }
}
