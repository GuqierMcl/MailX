//! The reviewed OAuth provider list. Provider-specific registrations and
//! identity verifiers are added here and nowhere else; `crate::auth` only
//! defines the neutral flow and the [`OAuthProvider`] trait.
use super::{gmail, microsoft};
use crate::auth::{OAuthError, OAuthProvider, ProviderRegistration};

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

/// Whether `provider_id` uses a fixed reviewed provider policy parameterized by
/// user-supplied Desktop OAuth client credentials (currently Gmail only).
pub(crate) fn is_custom_client_provider(provider_id: &str) -> bool {
    provider_id == gmail::PROVIDER_ID
}

/// Reconstructs the reviewed policy registration for an existing OAuth binding
/// (either a built-in active/legacy entry or a Gmail custom-client entry).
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
    let reg = lookup_registration(provider_id, registration_id)?.registration();
    (reg.client_id == client_id)
        .then(|| reg.clone())
        .ok_or(OAuthError::InvalidRegistration)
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
