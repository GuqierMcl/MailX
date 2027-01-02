//! Backend-only consumption of verified OAuth results. No caller-provided subject
//! or token is accepted by the public account configuration contract.
use super::*;
use crate::auth::credential::ProtocolCredential;
use crate::auth::{
    GrantBinding, ProviderRegistration, TokenManager, TokenSet, VerifiedAuthorization,
};
use rusqlite::OptionalExtension;

pub(crate) fn summary(
    binding: &GrantBinding,
    imap: &AuthRecord,
    smtp: &AuthRecord,
    account: &Account,
) -> Result<AccountAuthenticationSummary, AppError> {
    summary_with_graph(binding, imap, smtp, account, None)
}

pub(crate) fn summary_with_graph(
    binding: &GrantBinding,
    imap: &AuthRecord,
    smtp: &AuthRecord,
    account: &Account,
    graph_base_url: Option<&url::Url>,
) -> Result<AccountAuthenticationSummary, AppError> {
    let (imap_summary, smtp_summary) = match &account.connection {
        MailConnection::Graph { .. } => {
            let parsed;
            let url = match graph_base_url {
                Some(url) => url,
                None => {
                    let reconstructed = crate::providers::oauth::reconstruct_trusted_registration(
                        &binding.provider_id,
                        &binding.client_registration_id,
                        &binding.client_id,
                    )
                    .ok()
                    .and_then(|reg| reg.graph_base_url().cloned());
                    parsed = match reconstructed {
                        Some(url) => url,
                        None => url::Url::parse(
                            if binding
                                .issuer
                                .to_ascii_lowercase()
                                .starts_with("https://login.partner.microsoftonline.cn/")
                            {
                                crate::providers::microsoft::CHINA_GRAPH_BASE_URL
                            } else {
                                crate::providers::microsoft::GRAPH_BASE_URL
                            },
                        )
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                    };
                    &parsed
                }
            };
            let endpoint = TrustEndpoint::graph(url, &account.email_address);
            let proto = imap.protocol_summary(&endpoint);
            (proto.clone(), proto)
        }
        _ => (
            ProtocolAuthenticationSummary::from(
                &imap.summary(&TrustEndpoint::mail("imap", account.connection.imap()?)),
            ),
            ProtocolAuthenticationSummary::from(
                &smtp.summary(&TrustEndpoint::mail("smtp", account.connection.smtp()?)),
            ),
        ),
    };
    let grant_caps = crate::providers::oauth::grant_capabilities_for(
        &binding.provider_id,
        &binding.client_registration_id,
    );
    Ok(AccountAuthenticationSummary::OAuth2(
        OAuthAuthenticationSummary {
            configuration: OAuth2Configuration {
                provider_id: binding.provider_id.clone(),
                issuer: binding.issuer.clone(),
                client_registration_id: binding.client_registration_id.clone(),
                custom_client_id: grant_caps
                    .has_custom_client_id
                    .then(|| binding.client_id.clone()),
                authorization_subject: Some(binding.subject.clone()),
                target_mailbox_resource: Some(binding.mailbox.clone()),
                reauthorization: grant_caps.reauthorization,
                can_send: grant_caps.can_send,
                can_write: grant_caps.can_write,
            },
            state: OAuthAuthenticationState::Connected,
            imap: imap_summary,
            smtp: smtp_summary,
        },
    ))
}
fn binding_matches_registration(
    binding: &GrantBinding,
    registration: &ProviderRegistration,
) -> bool {
    binding.provider_id == registration.id
        && binding.client_id == registration.client_id
        && binding.client_registration_id == registration.registration_id
        && binding.resource == registration.resource
        && binding
            .scopes
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            == registration
                .scopes
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
}
fn registration_matches_policy(
    registration: &ProviderRegistration,
    policy: &ProviderRegistration,
) -> bool {
    // Persisted rows created before `device_authorization_endpoint` was added
    // to `ProviderRegistration` deserialize it as `None` via `#[serde(default)]`.
    // Accept `None` when the reviewed policy defines a device endpoint, while
    // still rejecting any non-`None` URL mismatch or tampering.
    let device_endpoint_ok = registration.device_authorization_endpoint
        == policy.device_authorization_endpoint
        || (registration.device_authorization_endpoint.is_none()
            && policy.device_authorization_endpoint.is_some());
    // Persisted rows created before `mobile_redirect_uri` was added deserialize
    // it as `None` via `#[serde(default)]`; accept `None` when the policy sets
    // one, while rejecting any mismatched or tampered non-`None` URI.
    let mobile_redirect_ok = registration.mobile_redirect_uri == policy.mobile_redirect_uri
        || (registration.mobile_redirect_uri.is_none() && policy.mobile_redirect_uri.is_some());
    registration.id == policy.id
        && registration.client_id == policy.client_id
        && registration.registration_id == policy.registration_id
        && registration.mail_policy == policy.mail_policy
        && registration.authorization_endpoint == policy.authorization_endpoint
        && registration.token_endpoint == policy.token_endpoint
        && device_endpoint_ok
        && mobile_redirect_ok
        && registration
            .scopes
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            == policy
                .scopes
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
        && registration.resource == policy.resource
        && registration.redirect_path == policy.redirect_path
        && registration.extra_authorize_params == policy.extra_authorize_params
        && registration.login_hint == policy.login_hint
        && registration.requires_client_secret == policy.requires_client_secret
        && registration.omit_refresh_scope == policy.omit_refresh_scope
        && registration
            .allowed_targets
            .iter()
            .collect::<std::collections::HashSet<_>>()
            == policy
                .allowed_targets
                .iter()
                .collect::<std::collections::HashSet<_>>()
}
#[cfg(test)]
pub(super) struct TestProviderPolicy {
    id: String,
    client_id: String,
    registration_id: String,
    authorization_endpoint: url::Url,
    token_endpoint: url::Url,
    device_authorization_endpoint: Option<url::Url>,
    scopes: Vec<String>,
    resource: Option<String>,
    allowed_targets: Vec<crate::auth::TokenTarget>,
    mail_policy: crate::auth::MailEndpointPolicy,
    redirect_path: String,
    mobile_redirect_uri: Option<String>,
    extra_authorize_params: Vec<(String, String)>,
    login_hint: bool,
    requires_client_secret: bool,
    omit_refresh_scope: bool,
}
#[cfg(test)]
impl From<&ProviderRegistration> for TestProviderPolicy {
    fn from(value: &ProviderRegistration) -> Self {
        Self {
            id: value.id.clone(),
            client_id: value.client_id.clone(),
            registration_id: value.registration_id.clone(),
            authorization_endpoint: value.authorization_endpoint.clone(),
            token_endpoint: value.token_endpoint.clone(),
            device_authorization_endpoint: value.device_authorization_endpoint.clone(),
            scopes: value.scopes.clone(),
            resource: value.resource.clone(),
            allowed_targets: value.allowed_targets.clone(),
            mail_policy: value.mail_policy.clone(),
            redirect_path: value.redirect_path.clone(),
            mobile_redirect_uri: value.mobile_redirect_uri.clone(),
            extra_authorize_params: value.extra_authorize_params.clone(),
            login_hint: value.login_hint,
            requires_client_secret: value.requires_client_secret,
            omit_refresh_scope: value.omit_refresh_scope,
        }
    }
}
#[cfg(test)]
impl TestProviderPolicy {
    fn matches(&self, value: &ProviderRegistration) -> bool {
        self.id == value.id
            && self.mail_policy == value.mail_policy
            && self.client_id == value.client_id
            && self.registration_id == value.registration_id
            && self.authorization_endpoint == value.authorization_endpoint
            && self.token_endpoint == value.token_endpoint
            && self.device_authorization_endpoint == value.device_authorization_endpoint
            && self
                .scopes
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                == value
                    .scopes
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
            && self.resource == value.resource
            && self.redirect_path == value.redirect_path
            && self.mobile_redirect_uri == value.mobile_redirect_uri
            && self.extra_authorize_params == value.extra_authorize_params
            && self.login_hint == value.login_hint
            && self.requires_client_secret == value.requires_client_secret
            && self.omit_refresh_scope == value.omit_refresh_scope
            && self
                .allowed_targets
                .iter()
                .collect::<std::collections::HashSet<_>>()
                == value
                    .allowed_targets
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
    }
}
impl AccountService {
    pub(crate) fn oauth_managers_for_shutdown(&mut self) -> Vec<Arc<TokenManager>> {
        self.oauth_shutdown
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut all = self
            .oauth_managers
            .lock()
            .map(|managers| managers.values().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        if let Ok(retired) = self.retired_oauth_managers.lock() {
            all.extend(retired.iter().map(|(_, manager)| manager.clone()));
        }
        for manager in &all {
            // A poisoned admission mutex also rejects every new resolution.
            let _ = manager.close_admission();
        }
        all
    }
    fn load_oauth_registration(
        &self,
        binding: &GrantBinding,
    ) -> Result<ProviderRegistration, AppError> {
        let text: Option<String> = self
            .storage
            .db
            .query_row(
                "SELECT configuration_json FROM oauth_client_registrations WHERE id=?1",
                [&binding.client_registration_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(text) = text {
            return serde_json::from_str(&text)
                .map_err(|_| AppError::new(ErrorCode::StorageIncompatible));
        }
        // Synced/restored OAuth accounts may not yet have a local SQLite row in
        // `oauth_client_registrations`; reconstruct the reviewed policy (active,
        // legacy, or Gmail BYO policy) before falling back to SecretMissing.
        if let Ok(policy) = crate::providers::oauth::reconstruct_trusted_registration(
            &binding.provider_id,
            &binding.client_registration_id,
            &binding.client_id,
        ) {
            return Ok(policy);
        }
        Err(AppError::new(ErrorCode::SecretMissing))
    }
    #[cfg(test)]
    pub(crate) fn trust_test_oauth_policy(&mut self, registration: &ProviderRegistration) {
        self.trusted_oauth_test_providers
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                registration.id.clone(),
                TestProviderPolicy::from(registration),
            );
    }
    pub(super) fn oauth_cleanup_pending(&self, key: &str) -> bool {
        self.retired_oauth_managers
            .lock()
            .map(|retired| {
                retired
                    .iter()
                    .any(|(retired_key, manager)| retired_key == key && !manager.is_drained())
            })
            .unwrap_or(true)
    }
    /// Keep an invalidated manager until its owned refresh/persistence work
    /// drains. Earlier retirements that already drained are dropped first, so
    /// the list stays bounded and their in-memory grants are released.
    fn retire_oauth_manager(&self, key: String, manager: Arc<TokenManager>) {
        manager.invalidate();
        if let Ok(mut retired) = self.retired_oauth_managers.lock() {
            // Invalidated managers never start new secret work, so one that is
            // drained now stays drained.
            retired.retain(|(_, previous)| !previous.is_drained());
            retired.push((key, manager));
        }
    }
    pub(super) fn invalidate_oauth_refs(&self, keys: &[String]) {
        if let Ok(mut managers) = self.oauth_managers.lock() {
            for key in keys {
                if let Some(manager) = managers.remove(key) {
                    self.retire_oauth_manager(key.clone(), manager);
                }
            }
        }
    }
    pub(super) fn invalidate_account_oauth(&self, account_id: &str) {
        if let Ok(mut managers) = self.oauth_managers.lock() {
            let prefix = format!("mailx/{account_id}/");
            let keys: Vec<String> = managers
                .keys()
                .filter(|key| key.starts_with(&prefix))
                .cloned()
                .collect();
            for key in keys {
                if let Some(manager) = managers.remove(&key) {
                    self.retire_oauth_manager(key, manager);
                }
            }
        }
    }
    pub(super) fn protocol_credential(
        &self,
        profile: &AuthRecord,
        account: &Account,
    ) -> Result<ProtocolCredential, sync_plan::PlanError> {
        self.protocol_credential_with_graph(profile, account, None)
    }

    pub(super) fn protocol_credential_with_graph(
        &self,
        profile: &AuthRecord,
        account: &Account,
        graph_base_url: Option<&str>,
    ) -> Result<ProtocolCredential, sync_plan::PlanError> {
        if self
            .oauth_shutdown
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(sync_plan::PlanError::CredentialMissing);
        }
        if profile.oauth.is_none() {
            return self
                .secrets
                .get(&profile.secret_ref)?
                .map(ProtocolCredential::Password)
                .ok_or(sync_plan::PlanError::CredentialMissing);
        }
        let mut managers = self
            .oauth_managers
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let binding = profile
            .oauth
            .as_ref()
            .ok_or(sync_plan::PlanError::CredentialMissing)?;
        let registration = if let Some(registration) = self
            .oauth_registrations
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&binding.client_registration_id)
            .cloned()
        {
            registration
        } else {
            let registration = self.load_oauth_registration(binding)?;
            let matched_policy = crate::providers::oauth::reconstruct_trusted_registration(
                &binding.provider_id,
                &binding.client_registration_id,
                &binding.client_id,
            )
            .ok()
            .filter(|policy| registration_matches_policy(&registration, policy));
            if let Some(policy) = matched_policy {
                if registration.id != binding.provider_id {
                    return Err(sync_plan::PlanError::CredentialUntrusted);
                }
                policy
            } else {
                #[cfg(test)]
                let trusted = self
                    .trusted_oauth_test_providers
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get(&registration.id)
                    .is_some_and(|policy| policy.matches(&registration));
                #[cfg(not(test))]
                let trusted = false;
                if !trusted || registration.id != binding.provider_id {
                    return Err(sync_plan::PlanError::CredentialUntrusted);
                }
                registration
            }
        };
        if !binding_matches_registration(binding, &registration) {
            return Err(sync_plan::PlanError::CredentialUntrusted);
        }
        registration
            .validate_connection_target(&binding.mailbox, &account.connection, graph_base_url)
            .map_err(|_| sync_plan::PlanError::CredentialUntrusted)?;
        if let Some(manager) = managers.get(&profile.secret_ref) {
            return Ok(ProtocolCredential::ManagedOAuth2(manager.clone()));
        }
        let stored = self
            .secrets
            .get(&profile.secret_ref)?
            .ok_or(sync_plan::PlanError::CredentialMissing)?;
        let tokens = TokenSet::decode_secret(&stored)
            .map_err(|_| AppError::new(ErrorCode::SecretMissing))?;
        let provider = crate::providers::oauth::rejection_provider_for(
            &registration.id,
            &registration.registration_id,
        );
        let mut manager = TokenManager::new(
            registration,
            self.secrets.clone(),
            profile.secret_ref.clone(),
        )
        .map_err(|_| AppError::new(ErrorCode::Unsupported))?
        .with_provider(provider);
        manager
            .restore(tokens)
            .map_err(|_| AppError::new(ErrorCode::SecretMissing))?;
        let manager = Arc::new(manager);
        managers.insert(profile.secret_ref.clone(), manager.clone());
        Ok(ProtocolCredential::ManagedOAuth2(manager))
    }
    /// Whether `account_id` still has an OAuth grant with a refresh token and
    /// no recorded reauthorization requirement.
    pub(crate) fn oauth_grant_usable(&self, account_id: &str) -> bool {
        let Ok(snapshot) = self.storage.load(account_id) else {
            return false;
        };
        if !matches!(
            snapshot.account.authentication,
            AccountAuthenticationSummary::OAuth2(_)
        ) {
            return false;
        }
        let oauth_profiles: Vec<_> = snapshot
            .profiles
            .iter()
            .filter(|profile| profile.oauth.is_some())
            .collect();
        if oauth_profiles.is_empty() {
            return false;
        }
        oauth_profiles.iter().all(|profile| {
            let needs_client_secret = profile.oauth.as_ref().is_some_and(|binding| {
                crate::providers::oauth::registration_requires_client_secret(
                    &binding.provider_id,
                    &binding.client_registration_id,
                    &binding.client_id,
                )
            });
            let manager_usable = self.oauth_managers.lock().ok().and_then(|managers| {
                managers
                    .get(&profile.secret_ref)
                    .map(|manager| manager.is_valid() && !manager.needs_reauthorization())
            });
            match manager_usable {
                Some(usable) => usable,
                None => self
                    .secrets
                    .get(&profile.secret_ref)
                    .ok()
                    .flatten()
                    .and_then(|value| TokenSet::decode_secret(&value).ok())
                    .is_some_and(|tokens| {
                        tokens.refresh_token.is_some()
                            && (!needs_client_secret || tokens.client_secret.is_some())
                    }),
            }
        })
    }
    pub(crate) fn prepare_oauth_reauthorization(
        &self,
        account_id: &str,
        expected_revision: u32,
    ) -> Result<
        (
            CreateAccountRequest,
            crate::net::NetRoute,
            GrantBinding,
            Option<crate::secrets::SecretValue>,
        ),
        AppError,
    > {
        validate_uuid(account_id, "accountId")?;
        let snapshot = self.storage.load(account_id)?;
        let account = snapshot.account;
        if account.revision != expected_revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let AccountAuthenticationSummary::OAuth2(auth) = account.authentication else {
            return Err(AppError::new(ErrorCode::Unsupported));
        };
        let oauth_profile = snapshot
            .profiles
            .iter()
            .find(|profile| profile.oauth.is_some())
            .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
        let binding = oauth_profile
            .oauth
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
        let stored_client_secret = self
            .secrets
            .get(&oauth_profile.secret_ref)?
            .and_then(|value| TokenSet::decode_secret(&value).ok())
            .and_then(|tokens| tokens.client_secret);
        let mut route = self
            .image_route(account_id)
            .map_err(|_| AppError::new(ErrorCode::SecretMissing))?;
        route.image_proxy_dns = false;
        Ok((
            CreateAccountRequest {
                request_id: new_id(),
                config: AccountConfigInput {
                    display_name: account.display_name,
                    color: account.color,
                    sender_name: account.sender_name,
                    use_provider_icon: account.use_provider_icon,
                    sync_window: account.sync_window,
                    sync_interval: account.sync_interval,
                    offline_window: account.offline_window,
                    email_address: account.email_address,
                    provider_id: account.provider_id,
                    connection: account.connection,
                    authentication: AuthenticationInput::OAuth2 {
                        configuration: auth.configuration,
                    },
                    route: RouteInput::Direct,
                },
            },
            route,
            binding,
            stored_client_secret,
        ))
    }
    /// Checks whether `request_id` was already consumed for an imported-token
    /// account creation. Returns `Ok(Some(account))` if the existing account
    /// matches `email_address`, `Err(IdempotencyConflict)` if removed or
    /// mismatched, and `Ok(None)` if fresh.
    pub(crate) fn check_imported_token_create_replay(
        &self,
        request_id: &str,
        email_address: &str,
    ) -> Result<Option<Account>, AppError> {
        validate_uuid(request_id, "requestId")?;
        if self.storage.create_request_was_removed(request_id)? {
            return Err(AppError::new(ErrorCode::IdempotencyConflict));
        }
        if let Some((account_id, _)) = self.storage.create_request(request_id)? {
            let account = self.get(&account_id)?;
            if account
                .email_address
                .eq_ignore_ascii_case(email_address.trim())
            {
                return Ok(Some(account));
            }
            return Err(AppError::new(ErrorCode::IdempotencyConflict));
        }
        Ok(None)
    }

    pub(crate) fn reauthorize_oauth(
        &mut self,
        account_id: &str,
        expected_revision: u32,
        authorization: VerifiedAuthorization,
        registration: ProviderRegistration,
    ) -> Result<Account, AppError> {
        self.reauthorize_oauth_inner(
            account_id,
            expected_revision,
            authorization,
            registration,
            false,
        )
    }

    /// Renews an imported-token OAuth account in place, allowing client and
    /// scope-profile rotation within the same mail backend while strictly
    /// enforcing deterministic subject and mailbox equality.
    pub(crate) fn reauthorize_imported_token(
        &mut self,
        account_id: &str,
        expected_revision: u32,
        authorization: VerifiedAuthorization,
        registration: ProviderRegistration,
    ) -> Result<Account, AppError> {
        self.reauthorize_oauth_inner(
            account_id,
            expected_revision,
            authorization,
            registration,
            true,
        )
    }

    fn reauthorize_oauth_inner(
        &mut self,
        account_id: &str,
        expected_revision: u32,
        authorization: VerifiedAuthorization,
        registration: ProviderRegistration,
        imported_token_mode: bool,
    ) -> Result<Account, AppError> {
        if self
            .oauth_shutdown
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(AppError::new(ErrorCode::CoreNotReady));
        }
        validate_uuid(account_id, "accountId")?;
        self.recover()?;
        let old = self.storage.load(account_id)?;
        if old.account.revision != expected_revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        registration
            .validate_connection_target(
                &old.account.email_address,
                &old.account.connection,
                old.graph_base_url.as_deref(),
            )
            .map_err(|_| AppError::validation("authentication"))?;
        let old_binding = old
            .profiles
            .iter()
            .find_map(|profile| profile.oauth.as_ref())
            .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
        let mut binding = authorization.binding;
        let allow_client_rotation = crate::providers::oauth::allows_client_rotation(
            &old_binding.provider_id,
            &old_binding.client_registration_id,
            &registration.registration_id,
        );
        if imported_token_mode {
            let old_caps = crate::providers::oauth::grant_capabilities_for(
                &old_binding.provider_id,
                &old_binding.client_registration_id,
            );
            let new_caps = crate::providers::oauth::grant_capabilities_for(
                &registration.id,
                &registration.registration_id,
            );
            if old_caps.reauthorization != OAuthReauthorizationMode::ImportedToken
                || new_caps.reauthorization != OAuthReauthorizationMode::ImportedToken
            {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
        }
        let registration_policy_ok = !allow_client_rotation
            || crate::providers::oauth::reconstruct_trusted_registration(
                &registration.id,
                &registration.registration_id,
                &registration.client_id,
            )
            .ok()
            .is_some_and(|policy| registration_matches_policy(&registration, &policy));
        #[cfg(test)]
        let registration_policy_ok = registration_policy_ok
            || self
                .trusted_oauth_test_providers
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&registration.id)
                .is_some_and(|policy| policy.matches(&registration));
        let issuer_ok = imported_token_mode || binding.issuer == old_binding.issuer;
        if !binding_matches_registration(&binding, &registration)
            || !registration_policy_ok
            || (!allow_client_rotation
                && (!binding_matches_registration(old_binding, &registration)
                    || binding.client_registration_id != old_binding.client_registration_id))
            || binding.subject != old_binding.subject
            || !issuer_ok
            || binding.provider_id != old_binding.provider_id
            || !binding
                .mailbox
                .eq_ignore_ascii_case(&old.account.email_address)
            || registration.registration_id != binding.client_registration_id
        {
            return Err(AppError::validation("authentication"));
        }
        binding.generation = old_binding
            .generation
            .checked_add(1)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        self.commit_reauthorized_grant(
            account_id,
            expected_revision,
            old,
            binding,
            authorization.tokens,
            registration,
        )
    }

    fn commit_reauthorized_grant(
        &mut self,
        account_id: &str,
        expected_revision: u32,
        old: Snapshot,
        binding: GrantBinding,
        tokens: TokenSet,
        registration: ProviderRegistration,
    ) -> Result<Account, AppError> {
        let mut snapshot = old.clone();
        let mut writes = Vec::new();
        let graph_base_url = registration.graph_base_url().cloned();
        for profile in &mut snapshot.profiles {
            if profile.oauth.is_some() {
                profile.generation = next_version(profile.generation)?;
                profile.secret_ref = secret_key(account_id);
                profile.oauth = Some(binding.clone());
                if let Some(ref base_url) = graph_base_url {
                    profile.trusted_endpoints = vec![TrustEndpoint::graph(
                        base_url,
                        &snapshot.account.email_address,
                    )];
                }
                writes.push((
                    profile.secret_ref.clone(),
                    tokens
                        .encode_secret()
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                ));
            }
        }
        if let Some(ref base_url) = graph_base_url {
            snapshot.graph_base_url = Some(base_url.as_str().to_owned());
        }
        snapshot.account.revision = next_version(expected_revision)?;
        snapshot.account.updated_at = now();
        let imap = snapshot
            .profile(&old.account.authentication.receive().id)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        let smtp = snapshot
            .profile(&old.account.authentication.submit().id)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        snapshot.account.authentication = summary_with_graph(
            &binding,
            imap,
            smtp,
            &snapshot.account,
            registration.graph_base_url(),
        )?;
        let retained = snapshot.refs();
        let journal = Journal {
            id: new_id(),
            expected_revision: Some(expected_revision),
            new_refs: writes.iter().map(|(key, _)| key.clone()).collect(),
            retired_refs: old
                .refs()
                .into_iter()
                .filter(|key| !retained.contains(key))
                .collect(),
            snapshot: snapshot.into(),
            create_request: None,
            applied: false,
        };
        self.storage.db.execute(
            "INSERT INTO oauth_client_registrations(id,provider_id,configuration_json)
             VALUES (?1,?2,?3)
             ON CONFLICT(id) DO UPDATE SET configuration_json=excluded.configuration_json
             WHERE provider_id=excluded.provider_id",
            rusqlite::params![
                registration.registration_id,
                registration.id,
                crate::storage::encode(&registration)?
            ],
        )?;
        let account = self.commit(journal, writes)?;
        self.oauth_registrations
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(registration.registration_id.clone(), registration);
        Ok(account)
    }
    /// The value is produced only by a completed, identity-verified session.
    /// Moving it here consumes the authorization result exactly once.
    pub(crate) fn create_oauth(
        &mut self,
        mut request: CreateAccountRequest,
        authorization: VerifiedAuthorization,
        registration: ProviderRegistration,
    ) -> Result<Account, AppError> {
        if self
            .oauth_shutdown
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(AppError::new(ErrorCode::CoreNotReady));
        }
        normalize_oauth_request(&mut request)?;
        validate_uuid(&request.request_id, "requestId")?;
        let binding = authorization.binding;
        registration
            .validate_connection_target(
                &binding.mailbox,
                &request.config.connection,
                registration.graph_base_url().map(url::Url::as_str),
            )
            .map_err(|_| AppError::validation("authentication"))?;
        if !binding_matches_registration(&binding, &registration)
            || !binding
                .mailbox
                .eq_ignore_ascii_case(&request.config.email_address)
            || registration.registration_id != binding.client_registration_id
            || registration.id != binding.provider_id
        {
            return Err(AppError::validation("authentication"));
        }
        let (mut profile, mut connection) = request.config.split();
        validate_profile(&mut profile)?;
        validate_connection(&mut connection)?;
        if !matches!(
            connection.authentication,
            AuthenticationInput::OAuth2 { .. }
        ) {
            return Err(AppError::validation("authentication"));
        }
        if self.storage.create_request(&request.request_id)?.is_some()
            || self
                .storage
                .create_request_was_removed(&request.request_id)?
        {
            return Err(AppError::new(ErrorCode::IdempotencyConflict));
        }
        self.recover()?;
        let id = new_id();
        let secret_ref = secret_key(&id);
        let trusted_endpoints = match &connection.connection {
            MailConnection::Graph { .. } => {
                let base_url = registration
                    .graph_base_url()
                    .ok_or_else(|| AppError::validation("authentication"))?;
                vec![TrustEndpoint::graph(base_url, &connection.email_address)]
            }
            _ => vec![
                TrustEndpoint::mail("imap", connection.connection.imap()?),
                TrustEndpoint::mail("smtp", connection.connection.smtp()?),
            ],
        };
        let auth = AuthRecord {
            id: new_id(),
            generation: 1,
            secret_ref: secret_ref.clone(),
            trusted_endpoints,
            oauth: Some(binding.clone()),
        };
        let mut writes = vec![(
            secret_ref,
            authorization
                .tokens
                .encode_secret()
                .map_err(|_| AppError::new(ErrorCode::Internal))?,
        )];
        let (route, proxy_secret) = self.build_route(&id, connection.route, None, &mut writes)?;
        let timestamp = now();
        let placeholder_endpoint = auth.trusted_endpoints[0].clone();
        let mut account = Account {
            id,
            revision: 1,
            display_name: profile.display_name,
            color: profile.color,
            sender_name: profile.sender_name,
            use_provider_icon: profile.use_provider_icon,
            icon: None,
            sync_window: profile.sync_window,
            sync_interval: profile.sync_interval,
            offline_window: profile.offline_window,
            email_address: connection.email_address,
            provider_id: connection.provider_id,
            mailbox_source_id: new_id(),
            connection: connection.connection,
            authentication: AccountAuthenticationSummary::Password(PasswordAuthenticationSummary {
                mode: AuthenticationMode::Shared,
                imap: auth.summary(&placeholder_endpoint),
                smtp: auth.summary(&placeholder_endpoint),
            }),
            default_route_revision: matches!(route, RouteConfig::Inherit)
                .then_some(self.default_route_revision()),
            route,
            route_revision: 1,
            connection_status: ConnectionStatus::Unverified,
            created_at: timestamp.clone(),
            updated_at: timestamp,
        };
        account.authentication = summary_with_graph(
            &binding,
            &auth,
            &auth,
            &account,
            registration.graph_base_url(),
        )?;
        let journal = Journal {
            id: new_id(),
            expected_revision: None,
            new_refs: writes.iter().map(|(key, _)| key.clone()).collect(),
            retired_refs: vec![],
            snapshot: Snapshot {
                account,
                profiles: vec![auth],
                proxy_secret,
                graph_base_url: registration.graph_base_url().map(|u| u.as_str().to_owned()),
                local_folder_source_policy: LocalFolderSourcePolicy::default(),
                confirm_authoritative_destroy: false,
            }
            .into(),
            create_request: Some((request.request_id, format!("oauth:{}", binding.grant_id))),
            applied: false,
        };
        self.storage.db.execute(
            "INSERT INTO oauth_client_registrations(id,provider_id,configuration_json)
             VALUES (?1,?2,?3)
             ON CONFLICT(id) DO UPDATE SET configuration_json=excluded.configuration_json
             WHERE provider_id=excluded.provider_id",
            rusqlite::params![
                registration.registration_id,
                registration.id,
                crate::storage::encode(&registration)?
            ],
        )?;
        let account = self.commit(journal, writes)?;
        self.oauth_registrations
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(registration.registration_id.clone(), registration);
        Ok(account)
    }
}

pub(crate) fn normalize_oauth_request(request: &mut CreateAccountRequest) -> Result<(), AppError> {
    let mut connection = request.config.clone().split().1;
    validate_connection(&mut connection)?;
    request.config.email_address = connection.email_address;
    request.config.connection = connection.connection;
    request.config.route = connection.route;
    Ok(())
}

/// The request that creates an account from a signed-in session. The address
/// is the one the mail server accepted; servers and login names come from the
/// reviewed registration, and the route is the one chosen for sign-in. Nothing
/// here is taken from the page except the profile.
pub(crate) fn create_request(
    registration: &ProviderRegistration,
    mailbox: &str,
    route: RouteInput,
    request_id: String,
    profile: AccountProfileInput,
) -> CreateAccountRequest {
    let connection = registration.mail_connection(mailbox);
    CreateAccountRequest {
        request_id,
        config: AccountConfigInput {
            display_name: profile.display_name,
            color: profile.color,
            sender_name: profile.sender_name,
            use_provider_icon: profile.use_provider_icon,
            sync_window: profile.sync_window,
            sync_interval: profile.sync_interval,
            offline_window: profile.offline_window,
            email_address: mailbox.trim().to_owned(),
            provider_id: Some(registration.id.clone()),
            connection,
            authentication: AuthenticationInput::OAuth2 {
                configuration: {
                    let grant_caps = crate::providers::oauth::grant_capabilities_for(
                        &registration.id,
                        &registration.registration_id,
                    );
                    OAuth2Configuration {
                        provider_id: registration.id.clone(),
                        // Placeholder: the verified issuer replaces it on creation.
                        issuer: String::new(),
                        client_registration_id: registration.registration_id.clone(),
                        custom_client_id: grant_caps
                            .has_custom_client_id
                            .then(|| registration.client_id.clone()),
                        authorization_subject: None,
                        target_mailbox_resource: Some(mailbox.trim().to_owned()),
                        reauthorization: grant_caps.reauthorization,
                        can_send: grant_caps.can_send,
                        can_write: grant_caps.can_write,
                    }
                },
            },
            route,
        },
    }
}

/// Resolve a temporary authorization route without saving proxy/mail secrets.
/// `Inherit` resolves through the active application default route so OAuth
/// sign-in follows the exact same route policy as sync, sending and draft checks.
pub(crate) fn authorization_route(
    route: &RouteInput,
    default_route: crate::net::NetRoute,
) -> Result<crate::net::NetRoute, AppError> {
    let mut route = route.clone();
    validate_route(&mut route)?;
    match route {
        RouteInput::Direct => Ok(crate::net::NetRoute::default()),
        RouteInput::Inherit => Ok(default_route),
        RouteInput::Custom {
            proxy_kind,
            host,
            port,
            authentication,
            ..
        } => {
            let auth = authentication
                .map(|auth| match auth.password {
                    SecretUpdate::Replace { value } => Ok((auth.username, value)),
                    SecretUpdate::Keep => Err(AppError::validation("route.authentication")),
                })
                .transpose()?;
            Ok(crate::net::NetRoute {
                image_proxy_dns: false,
                proxy: Some(crate::net::ProxyRoute {
                    kind: proxy_kind,
                    host,
                    port,
                    auth,
                }),
                ..crate::net::NetRoute::default()
            })
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::secrets::test_support::MemorySecrets;
    use serde_json::json;
    use tempfile::TempDir;

    fn registration() -> ProviderRegistration {
        ProviderRegistration {
            id: "fixture".into(),
            registration_id: "fixture-app".into(),
            client_id: "public-client".into(),
            authorization_endpoint: "https://fixture.invalid/authorize".parse().unwrap(),
            token_endpoint: "https://fixture.invalid/token".parse().unwrap(),
            device_authorization_endpoint: None,
            scopes: vec!["mail".into()],
            allowed_targets: vec![],
            mail_policy: crate::auth::MailEndpointPolicy::ImapSmtp {
                imap: crate::auth::MailProtocolPolicy {
                    host: "imap.example.com".into(),
                    port: 993,
                    tls: TlsMode::Implicit,
                    login: crate::auth::MailLoginPolicy::Fixed("lin".into()),
                },
                smtp: crate::auth::MailProtocolPolicy {
                    host: "smtp.example.com".into(),
                    port: 465,
                    tls: TlsMode::Implicit,
                    login: crate::auth::MailLoginPolicy::Fixed("lin".into()),
                },
            },
            resource: Some("urn:mail".into()),
            redirect_path: "/callback".into(),
            mobile_redirect_uri: None,
            extra_authorize_params: vec![],
            login_hint: false,
            requires_client_secret: false,
            omit_refresh_scope: false,
        }
    }
    fn verified(subject: &str) -> VerifiedAuthorization {
        VerifiedAuthorization {
            binding: GrantBinding {
                provider_id: "fixture".into(),
                issuer: "https://fixture.invalid".into(),
                client_registration_id: "fixture-app".into(),
                client_id: "public-client".into(),
                subject: subject.into(),
                mailbox: "lin@example.com".into(),
                grant_id: new_id(),
                generation: 1,
                resource: Some("urn:mail".into()),
                scopes: vec!["mail".into()],
            },
            tokens: TokenSet {
                access_token: SecretValue::new("opaque-access-never-public".into()),
                refresh_token: Some(SecretValue::new("opaque-refresh-never-public".into())),
                expires_at: u64::MAX,
                target: None,
                scopes: vec!["mail".into()],
                client_secret: None,
            },
        }
    }
    fn request() -> CreateAccountRequest {
        let mut config = super::super::sync_plan::tests::config(json!({"kind":"direct"}));
        config["authentication"] = json!({"kind":"oauth2","configuration":{"providerId":"untrusted-front-end","issuer":"https://attacker.invalid","clientRegistrationId":"attacker","authorizationSubject":"attacker-subject","targetMailboxResource":null}});
        serde_json::from_value(json!({"requestId":new_id(),"config":config})).unwrap()
    }
    fn fixture() -> (TempDir, AccountService, Account, Arc<MemorySecrets>) {
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();
        let account = service
            .create_oauth(request(), verified("stable-subject"), registration())
            .unwrap();
        (dir, service, account, secrets)
    }

    pub(crate) async fn account_for_smtp(
        core: &crate::MailxCore,
        port: u16,
        token: &'static str,
    ) -> Account {
        let (token_port, _server) = super::super::oauth_e2e_tests::refresh_server(token).await;
        let mut registration = registration();
        registration.token_endpoint = format!("http://127.0.0.1:{token_port}/token")
            .parse()
            .unwrap();
        registration.mail_policy.smtp_mut().host = "localhost".into();
        registration.mail_policy.smtp_mut().port = port;
        let authorization = verified("stable-subject");
        let mut request = request();
        let (imap, smtp) = registration.mail_connections(&authorization.binding.mailbox);
        request.config.connection = MailConnection::ImapSmtp { imap, smtp };
        core.accounts()
            .unwrap()
            .create_oauth(request, authorization, registration)
            .unwrap()
    }
    fn route_input(route: serde_json::Value) -> RouteInput {
        serde_json::from_value(route).unwrap()
    }
    fn profile() -> AccountProfileInput {
        serde_json::from_value(json!({"displayName":"Work","color":null})).unwrap()
    }
    #[test]
    fn a_new_oauth_account_uses_the_proven_address_and_the_registrations_servers() {
        use crate::auth::{GrantBinding, VerifiedAuthorization};
        // 1. Active Microsoft OAuth registrations use Microsoft Graph.
        for provider in ["microsoft-personal", "microsoft-work"] {
            let registration = crate::providers::oauth::lookup(provider)
                .unwrap()
                .registration()
                .clone();
            let request = create_request(
                &registration,
                " lin@contoso.com ",
                route_input(json!({"kind":"inherit"})),
                new_id(),
                profile(),
            );
            assert_eq!(request.config.email_address, "lin@contoso.com");
            assert_eq!(request.config.provider_id.as_deref(), Some(provider));
            let authorization = VerifiedAuthorization {
                binding: GrantBinding {
                    provider_id: registration.id.clone(),
                    issuer: "https://login.microsoftonline.com/t/v2.0".into(),
                    client_registration_id: registration.registration_id.clone(),
                    client_id: registration.client_id.clone(),
                    subject: "t/o".into(),
                    mailbox: "lin@contoso.com".into(),
                    grant_id: new_id(),
                    generation: 1,
                    resource: registration.resource.clone(),
                    scopes: registration.scopes.clone(),
                },
                tokens: TokenSet {
                    access_token: SecretValue::new(String::new()),
                    refresh_token: Some(SecretValue::new("refresh".into())),
                    expires_at: 0,
                    target: None,
                    scopes: registration.scopes.clone(),
                    client_secret: None,
                },
            };
            let dir = TempDir::new().unwrap();
            let mut service =
                AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
            let account = service
                .create_oauth(request, authorization, registration)
                .unwrap();
            let shown = service.get(&account.id).unwrap();
            for saved in [&account, &shown] {
                assert!(saved.connection.is_graph(), "{provider}");
                assert!(matches!(saved.route, RouteConfig::Inherit));
            }
            let plan = service.graph_plan(&account.id).unwrap().unwrap();
            assert_eq!(plan.base_url.as_str(), "https://graph.microsoft.com/v1.0");
        }

        // 2. Legacy v1 IMAP OAuth registrations remain supported with reviewed servers.
        for (provider, registration_id, smtp_host) in [
            (
                "microsoft-personal",
                "microsoft-personal-v1",
                "smtp-mail.outlook.com",
            ),
            ("microsoft-work", "microsoft-work-v1", "smtp.office365.com"),
        ] {
            let registration =
                crate::providers::oauth::lookup_registration(provider, registration_id)
                    .unwrap()
                    .registration()
                    .clone();
            let request = create_request(
                &registration,
                " lin@contoso.com ",
                route_input(json!({"kind":"inherit"})),
                new_id(),
                profile(),
            );
            assert_eq!(request.config.email_address, "lin@contoso.com");
            assert_eq!(request.config.provider_id.as_deref(), Some(provider));
            let authorization = VerifiedAuthorization {
                binding: GrantBinding {
                    provider_id: registration.id.clone(),
                    issuer: "https://login.microsoftonline.com/t/v2.0".into(),
                    client_registration_id: registration.registration_id.clone(),
                    client_id: registration.client_id.clone(),
                    subject: "t/o".into(),
                    mailbox: "lin@contoso.com".into(),
                    grant_id: new_id(),
                    generation: 1,
                    resource: registration.resource.clone(),
                    scopes: registration.scopes.clone(),
                },
                tokens: TokenSet {
                    access_token: SecretValue::new(String::new()),
                    refresh_token: Some(SecretValue::new("refresh".into())),
                    expires_at: 0,
                    target: None,
                    scopes: registration.scopes.clone(),
                    client_secret: None,
                },
            };
            let dir = TempDir::new().unwrap();
            let mut service =
                AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
            let account = service
                .create_oauth(request, authorization, registration)
                .unwrap();
            let shown = service.get(&account.id).unwrap();
            for saved in [&account, &shown] {
                assert_eq!(
                    saved.connection.imap().unwrap().host,
                    "outlook.office365.com",
                    "{provider}"
                );
                assert_eq!(
                    (
                        saved.connection.imap().unwrap().port,
                        saved.connection.imap().unwrap().tls
                    ),
                    (993, TlsMode::Implicit)
                );
                assert_eq!(saved.connection.imap().unwrap().username, "lin@contoso.com");
                assert_eq!(
                    saved.connection.smtp().unwrap().host,
                    smtp_host,
                    "{provider}"
                );
                assert_eq!(
                    (
                        saved.connection.smtp().unwrap().port,
                        saved.connection.smtp().unwrap().tls
                    ),
                    (587, TlsMode::StartTls)
                );
                assert_eq!(saved.connection.smtp().unwrap().username, "lin@contoso.com");
                assert!(matches!(saved.route, RouteConfig::Inherit));
            }
        }
    }
    #[test]
    fn sign_in_uses_the_same_route_as_saved_accounts() {
        // `inherit` is the app default route, which is direct today; the saved
        // account's sync and send route resolves it the same way.
        let (_dir, service, account, _) = fixture();
        let saved = service.image_route(&account.id).unwrap();
        assert!(saved.proxy.is_none());
        let default_route = service.resolve_default_net_route_app(false).unwrap();
        for kind in ["direct", "inherit"] {
            let route =
                authorization_route(&route_input(json!({"kind": kind})), default_route.clone())
                    .unwrap();
            assert!(route.proxy.is_none(), "{kind}");
            assert!(!route.image_proxy_dns, "{kind}");
            if kind == "inherit" {
                assert!(route.system_proxy, "{kind}");
            } else {
                assert!(!route.system_proxy, "{kind}");
            }
        }
        // A custom proxy is carried into sign-in; there is no fallback to direct.
        let route = authorization_route(
            &route_input(json!({
                "kind":"custom","proxyKind":"socks5","host":"127.0.0.1","port":1080,
                "dns":"proxy","authentication":null,"imageProxyDns":false
            })),
            default_route.clone(),
        );
        match route {
            Ok(route) => assert_eq!(route.proxy.as_ref().map(|p| p.port), Some(1080)),
            Err(error) => panic!("custom route rejected: {error:?}"),
        }
        // A broken proxy or a proxy secret that was not supplied is an error,
        // never a quiet direct connection.
        for bad in [
            json!({"kind":"custom","proxyKind":"socks5","host":"","port":1080,"dns":"proxy","authentication":null}),
            json!({"kind":"custom","proxyKind":"socks5","host":"127.0.0.1","port":0,"dns":"proxy","authentication":null}),
            json!({"kind":"custom","proxyKind":"socks5","host":"127.0.0.1","port":1080,"dns":"proxy",
                "authentication":{"username":"u","password":{"action":"keep"}}}),
        ] {
            assert!(authorization_route(&route_input(bad), default_route.clone()).is_err());
        }
    }
    #[test]
    fn verified_identity_overrides_untrusted_configuration_and_public_output_has_no_secrets() {
        let (_dir, service, account, _) = fixture();
        let AccountAuthenticationSummary::OAuth2(auth) =
            service.get(&account.id).unwrap().authentication
        else {
            panic!("OAuth summary expected")
        };
        assert_eq!(
            auth.configuration.authorization_subject.as_deref(),
            Some("stable-subject")
        );
        assert_eq!(auth.configuration.provider_id, "fixture");
        let output = serde_json::to_string(&account).unwrap();
        assert!(!output.contains("opaque-"));
        assert!(!output.contains("secretRef"));
        assert!(!output.contains("passwordConfigured"));
    }
    #[test]
    fn password_keep_cannot_reuse_an_oauth_secret_in_shared_or_separate_mode() {
        let (_dir, mut service, account, _) = fixture();
        for auth in [
            json!({"kind":"password","mode":"shared","password":{"action":"keep"}}),
            json!({"kind":"password","mode":"separate","imapPassword":{"action":"keep"},"smtpPassword":{"action":"replace","value":"fresh-password"}}),
        ] {
            let mut config = super::super::sync_plan::tests::config(json!({"kind":"direct"}));
            config["authentication"] = auth;
            let request = super::super::sync_plan::tests::connection_update(
                &account.id,
                account.revision,
                config,
            );
            assert_eq!(
                service.update_connection(request).unwrap_err().code,
                ErrorCode::Validation
            );
            assert!(service.get(&account.id).unwrap().authentication.is_oauth());
        }
    }
    #[test]
    fn reauthorization_checks_subject_and_revision_then_retires_old_manager() {
        let (_dir, mut service, account, _) = fixture();
        let plan = service.sync_plan(&account.id).unwrap();
        let ProtocolCredential::ManagedOAuth2(manager) = plan.login.credential else {
            panic!("managed credential expected")
        };
        assert_eq!(
            service
                .reauthorize_oauth(&account.id, 1, verified("wrong-subject"), registration())
                .unwrap_err()
                .code,
            ErrorCode::Validation
        );
        assert!(manager.is_valid());
        let changed = service
            .reauthorize_oauth(&account.id, 1, verified("stable-subject"), registration())
            .unwrap();
        assert_eq!(changed.revision, 2);
        assert_eq!(changed.authentication.receive().generation, 2);
        assert!(!manager.is_valid());
        assert_eq!(
            service
                .reauthorize_oauth(&account.id, 1, verified("stable-subject"), registration())
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
    }
    #[test]
    fn the_verified_issuer_may_differ_per_tenant_but_reauthorization_must_keep_it() {
        // Registration matching ignores the issuer: tenants differ per account.
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let mut tenant = verified("stable-subject");
        tenant.binding.issuer = "https://login.fixture.invalid/tenant-a/v2.0".into();
        let account = service
            .create_oauth(request(), tenant, registration())
            .unwrap();
        let AccountAuthenticationSummary::OAuth2(auth) = &account.authentication else {
            panic!()
        };
        assert_eq!(
            auth.configuration.issuer,
            "https://login.fixture.invalid/tenant-a/v2.0"
        );
        // Same subject under another tenant's issuer is a different identity.
        let mut other = verified("stable-subject");
        other.binding.issuer = "https://login.fixture.invalid/tenant-b/v2.0".into();
        assert_eq!(
            service
                .reauthorize_oauth(&account.id, 1, other, registration())
                .unwrap_err()
                .code,
            ErrorCode::Validation
        );
        let mut same = verified("stable-subject");
        same.binding.issuer = "https://login.fixture.invalid/tenant-a/v2.0".into();
        let changed = service
            .reauthorize_oauth(&account.id, 1, same, registration())
            .unwrap();
        let AccountAuthenticationSummary::OAuth2(auth) = &changed.authentication else {
            panic!()
        };
        assert_eq!(
            auth.configuration.issuer,
            "https://login.fixture.invalid/tenant-a/v2.0"
        );
    }
    #[test]
    fn removal_invalidates_issued_plans_and_missing_secret_is_reauthorization() {
        let (_dir, mut service, account, secrets) = fixture();
        let snapshot = service.storage.load(&account.id).unwrap();
        secrets.delete(&snapshot.profiles[0].secret_ref).unwrap();
        let AccountAuthenticationSummary::OAuth2(auth) =
            service.get(&account.id).unwrap().authentication
        else {
            panic!()
        };
        assert_eq!(auth.state, OAuthAuthenticationState::NeedsReauthorization);
        secrets
            .set(
                &snapshot.profiles[0].secret_ref,
                &verified("stable-subject").tokens.encode_secret().unwrap(),
            )
            .unwrap();
        let plan = service.sync_plan(&account.id).unwrap();
        let ProtocolCredential::ManagedOAuth2(manager) = plan.login.credential else {
            panic!()
        };
        service
            .remove(RemoveAccountRequest {
                account_id: account.id,
                expected_revision: 1,
                confirm_authoritative_destroy: false,
            })
            .unwrap();
        assert!(!manager.is_valid());
        assert!(
            secrets
                .get(&snapshot.profiles[0].secret_ref)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn legacy_password_snapshot_without_discriminator_or_oauth_field_still_decodes() {
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let request: CreateAccountRequest = serde_json::from_value(json!({"requestId":new_id(),"config":super::super::sync_plan::tests::config(json!({"kind":"direct"}))})).unwrap();
        let account = service.create(request).unwrap();
        let snapshot = service.storage.load(&account.id).unwrap();
        let mut value = serde_json::to_value(snapshot).unwrap();
        value["account"]["authentication"]
            .as_object_mut()
            .unwrap()
            .remove("kind");
        for profile in value["profiles"].as_array_mut().unwrap() {
            profile.as_object_mut().unwrap().remove("oauth");
        }
        let restored: Snapshot = serde_json::from_value(value).unwrap();
        assert!(!restored.account.authentication.is_oauth());
        assert!(
            restored
                .profiles
                .iter()
                .all(|profile| profile.oauth.is_none())
        );
    }
    #[test]
    fn altered_persisted_provider_endpoints_and_client_id_are_rejected_before_network() {
        for field in [
            "token_endpoint",
            "authorization_endpoint",
            "device_authorization_endpoint",
            "client_id",
            "scopes",
            "resource",
            "allowed_targets",
            "redirect_path",
            "requires_client_secret",
            "omit_refresh_scope",
        ] {
            let (dir, service, account, secrets) = fixture();
            let mut value = serde_json::to_value(registration()).unwrap();
            value[field] = match field {
                "scopes" => json!(["other"]),
                "allowed_targets" => {
                    json!([{ "resource": "https://attacker.invalid", "scopes": ["other"] }])
                }
                "requires_client_secret" | "omit_refresh_scope" => json!(true),
                _ => json!("https://attacker.invalid/token"),
            };
            service
                .storage
                .db
                .execute(
                    "UPDATE oauth_client_registrations SET configuration_json=?1",
                    [value.to_string()],
                )
                .unwrap();
            drop(service);
            let mut reopened = AccountService::open(dir.path(), secrets).unwrap();
            reopened.trust_test_oauth_policy(&registration());
            assert!(
                matches!(
                    reopened.sync_plan(&account.id),
                    Err(super::super::sync_plan::PlanError::CredentialUntrusted)
                ),
                "{field} must fail closed"
            );
        }
    }

    #[test]
    fn legacy_persisted_microsoft_registration_without_device_endpoint_is_accepted_and_tampering_is_rejected()
     {
        for (provider_id, registration_id, issuer) in [
            (
                "microsoft-personal",
                "microsoft-personal-v1",
                "https://login.microsoftonline.com/9188040d-6c67-4c5b-b112-36a304b66dad/v2.0",
            ),
            (
                "microsoft-work",
                "microsoft-work-v1",
                "https://login.microsoftonline.com/11111111-1111-1111-1111-111111111111/v2.0",
            ),
        ] {
            let registration =
                crate::providers::oauth::lookup_registration(provider_id, registration_id)
                    .unwrap()
                    .registration()
                    .clone();
            assert!(registration.device_authorization_endpoint.is_some());

            let dir = TempDir::new().unwrap();
            let secrets = Arc::new(MemorySecrets::default());
            let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();
            let mailbox = "lin@outlook.com";
            let authorization = VerifiedAuthorization {
                binding: GrantBinding {
                    provider_id: registration.id.clone(),
                    issuer: issuer.into(),
                    client_registration_id: registration.registration_id.clone(),
                    client_id: registration.client_id.clone(),
                    subject: "tenant/object".into(),
                    mailbox: mailbox.into(),
                    grant_id: new_id(),
                    generation: 1,
                    resource: registration.resource.clone(),
                    scopes: registration.scopes.clone(),
                },
                tokens: TokenSet {
                    access_token: SecretValue::new("opaque-access".into()),
                    refresh_token: Some(SecretValue::new("opaque-refresh".into())),
                    expires_at: u64::MAX,
                    target: None,
                    scopes: registration.scopes.clone(),
                    client_secret: None,
                },
            };
            let request = create_request(
                &registration,
                mailbox,
                route_input(json!({"kind":"direct"})),
                new_id(),
                profile(),
            );
            let account = service
                .create_oauth(request, authorization, registration.clone())
                .unwrap();

            // Simulate a pre-#327 persisted row that lacks fields added later.
            let stored_json: String = service
                .storage
                .db
                .query_row(
                    "SELECT configuration_json FROM oauth_client_registrations WHERE id=?1",
                    [&registration.registration_id],
                    |row| row.get(0),
                )
                .unwrap();
            let mut legacy_value: serde_json::Value = serde_json::from_str(&stored_json).unwrap();
            let obj = legacy_value.as_object_mut().unwrap();
            obj.remove("device_authorization_endpoint");
            obj.remove("requires_client_secret");
            obj.remove("omit_refresh_scope");
            service
                .storage
                .db
                .execute(
                    "UPDATE oauth_client_registrations SET configuration_json=?1 WHERE id=?2",
                    rusqlite::params![legacy_value.to_string(), registration.registration_id],
                )
                .unwrap();
            drop(service);

            let reopened = AccountService::open(dir.path(), secrets.clone()).unwrap();
            assert!(
                reopened.sync_plan(&account.id).is_ok(),
                "{registration_id} pre-#327 persisted row should remain trusted for IMAP sync"
            );
            assert!(
                reopened.smtp_plan(&account.id).is_ok(),
                "{registration_id} pre-#327 persisted row should remain trusted for SMTP submit"
            );
            let read_only = AccountService::open_read_only_sibling(dir.path(), &reopened).unwrap();
            assert!(
                read_only.sync_plan(&account.id).is_ok(),
                "{registration_id} pre-#327 persisted row should remain trusted on read-only WAL sibling"
            );
            assert!(
                read_only.smtp_plan(&account.id).is_ok(),
                "{registration_id} pre-#327 persisted row should remain trusted for SMTP on read-only WAL sibling"
            );
            drop(read_only);

            // Tampering `device_authorization_endpoint` to a different URL must still fail closed.
            let mut tampered_value = legacy_value;
            tampered_value["device_authorization_endpoint"] =
                json!("https://attacker.invalid/devicecode");
            reopened
                .storage
                .db
                .execute(
                    "UPDATE oauth_client_registrations SET configuration_json=?1 WHERE id=?2",
                    rusqlite::params![tampered_value.to_string(), registration.registration_id],
                )
                .unwrap();
            drop(reopened);

            let reopened_tampered = AccountService::open(dir.path(), secrets).unwrap();
            assert!(
                matches!(
                    reopened_tampered.sync_plan(&account.id),
                    Err(super::super::sync_plan::PlanError::CredentialUntrusted)
                ),
                "{registration_id} tampered device_authorization_endpoint must fail closed"
            );
            assert!(
                matches!(
                    reopened_tampered.smtp_plan(&account.id),
                    Err(super::super::sync_plan::PlanError::CredentialUntrusted)
                ),
                "{registration_id} tampered device_authorization_endpoint must fail closed for SMTP"
            );
        }

        // Injecting a `device_authorization_endpoint` into a policy whose device endpoint is `None`
        // (e.g. Gmail BYO OAuth) must always fail closed.
        let gmail_policy = crate::providers::gmail::custom_registration(
            "1234567890-abcdef.apps.googleusercontent.com",
        )
        .unwrap();
        assert!(gmail_policy.device_authorization_endpoint.is_none());
        assert!(registration_matches_policy(&gmail_policy, &gmail_policy));
        let mut tampered_gmail = gmail_policy.clone();
        tampered_gmail.device_authorization_endpoint =
            Some("https://attacker.invalid/devicecode".parse().unwrap());
        assert!(!registration_matches_policy(&tampered_gmail, &gmail_policy));
    }
    fn queued(
        service: &mut AccountService,
        account: &Account,
        now: chrono::DateTime<chrono::Utc>,
    ) -> crate::send::types::OutboxItem {
        let draft = service.draft_create(serde_json::from_value(json!({"accountId":account.id,"to":[{"name":null,"address":"to@example.org"}],"cc":[],"bcc":[],"subject":"test","bodyHtml":"hello","clientMutationId":new_id()})).unwrap(), "", crate::drafts::types::DraftOrigin::User).unwrap();
        service
            .queue_send(
                &crate::send::types::QueueSendRequest {
                    draft_id: draft.id,
                    expected_revision: draft.revision,
                    client_mutation_id: new_id(),
                    scheduled_at: None,
                    watch_reply_until: None,
                    openpgp: None,
                },
                0,
                now,
            )
            .unwrap()
            .0
    }
    #[test]
    fn send_admission_is_skipped_when_idle_and_reports_unrecoverable_grants_as_required() {
        use crate::accounts::SendAdmission;
        let (_dir, mut service, account, secrets) = fixture();
        let now = chrono::Utc::now();
        // Nothing due: no snapshot load, plan or token work.
        assert!(matches!(
            service.oauth_send_admission(&account.id, now).unwrap(),
            SendAdmission::NotRequired
        ));
        queued(&mut service, &account, now);
        assert!(matches!(
            service.oauth_send_admission(&account.id, now).unwrap(),
            SendAdmission::Ready { revision: 1, .. }
        ));
        // A missing grant never recovers by itself: ask for reauthorization
        // instead of promising an automatic resume.
        let key = service.storage.load(&account.id).unwrap().profiles[0]
            .secret_ref
            .clone();
        service.invalidate_oauth_refs(std::slice::from_ref(&key));
        secrets.delete(&key).unwrap();
        assert!(matches!(
            service.oauth_send_admission(&account.id, now).unwrap(),
            SendAdmission::Blocked("authorizationRequired")
        ));
        secrets
            .set(&key, &SecretValue::new("not a token set".into()))
            .unwrap();
        assert!(matches!(
            service.oauth_send_admission(&account.id, now).unwrap(),
            SendAdmission::Blocked("authorizationRequired")
        ));
        service.oauth_managers_for_shutdown();
        assert!(matches!(
            service.oauth_send_admission(&account.id, now).unwrap(),
            SendAdmission::Paused
        ));
    }
    #[test]
    fn password_alias_jobs_proceed_while_an_earlier_oauth_job_waits_for_a_grant() {
        use crate::accounts::{Next, SendAdmission, sync_plan::SubmitPlan};
        let (_dir, mut service, account, secrets) = fixture();
        let now = chrono::Utc::now();
        let primary = queued(&mut service, &account, now);
        let identities = service
            .identity_save(
                serde_json::from_value(json!({
                    "accountId":account.id,"address":"sales@example.net"
                }))
                .unwrap(),
            )
            .unwrap();
        let alias = identities
            .into_iter()
            .find(|identity| !identity.is_primary)
            .unwrap()
            .id
            .unwrap();
        service.identity_save_smtp(serde_json::from_value(json!({
            "accountId":account.id,"identityId":alias,
            "smtp":{"host":"smtp.example.net","port":465,"tls":"implicit","username":"sales"},
            "password":{"action":"replace","value":"alias-secret"}
        })).unwrap()).unwrap();
        service
            .identity_set_default(crate::SetDefaultIdentityRequest {
                account_id: account.id.clone(),
                identity_id: Some(alias),
            })
            .unwrap();
        let later = now + chrono::Duration::seconds(1);
        let grant_key = service.storage.load(&account.id).unwrap().profiles[0]
            .secret_ref
            .clone();
        secrets.delete(&grant_key).unwrap();
        // A new draft using the alias can still enter the queue after the
        // account's OAuth credential has become unavailable.
        let independent = queued(&mut service, &account, later);
        assert!(matches!(
            service.oauth_send_admission(&account.id, later).unwrap(),
            SendAdmission::Blocked("authorizationRequired")
        ));
        let blocked = service
            .record_oauth_send_blocked(&account.id, "authorizationRequired", later)
            .unwrap();
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].item.id, primary.id);
        let SendAdmission::Independent(id) =
            service.oauth_send_admission(&account.id, later).unwrap()
        else {
            panic!("alias must not require the account grant")
        };
        assert_eq!(id, independent.id);
        let Next::Job { job } = service
            .outbox_step(&account.id, later, Some(&id))
            .unwrap()
            .next
        else {
            panic!("alias must be claimable")
        };
        assert_eq!(job.item.id, independent.id);
        let SubmitPlan::Smtp {
            plan,
            account_server: false,
        } = service
            .submit_plan(&account.id, &job.envelope.from, &job.item.id)
            .unwrap()
        else {
            panic!("expected alias SMTP")
        };
        assert_eq!(
            plan.login.credential.secret().unwrap().expose_secret(),
            "alias-secret"
        );
        assert_eq!(service.outbox_read(&primary.id).unwrap().attempts, 0);
    }
    #[test]
    fn retired_managers_are_released_once_drained() {
        let (_dir, service, account, _) = fixture();
        let key = service.storage.load(&account.id).unwrap().profiles[0]
            .secret_ref
            .clone();
        for _ in 0..5 {
            service.sync_plan(&account.id).unwrap();
            service.invalidate_oauth_refs(std::slice::from_ref(&key));
        }
        let retired = service.retired_oauth_managers.lock().unwrap();
        assert_eq!(retired.len(), 1);
        assert!(!retired[0].1.is_valid());
        assert!(retired[0].1.cached_token().is_none());
    }
    #[test]
    fn authorization_wait_keeps_queue_and_attempts_and_pauses_an_existing_retry_window() {
        use crate::send::types::{OutboxError, OutboxState};
        let (_dir, mut service, account, _) = fixture();
        let start = chrono::Utc::now();
        let item = queued(&mut service, &account, start);
        service
            .record_oauth_send_blocked(&account.id, "authorizationRequired", start)
            .unwrap();
        let blocked = service.outbox_read(&item.id).unwrap();
        assert_eq!(blocked.state, OutboxState::Queued);
        assert_eq!(blocked.attempts, 0);
        assert_eq!(blocked.error.unwrap().reason, "authorizationRequired");
        let resume = start + chrono::Duration::days(3);
        service
            .clear_oauth_send_blocked(&account.id, resume, None)
            .unwrap();
        let super::super::Next::Job { job, .. } =
            service.outbox_step(&account.id, resume, None).unwrap().next
        else {
            panic!()
        };
        assert!((job.retry_started_at - resume).num_milliseconds().abs() < 2);
        service
            .outbox_requeue(&item.id, resume, &OutboxError::reason("connect"), resume)
            .unwrap();
        service
            .record_oauth_send_blocked(&account.id, "authorizationRequired", resume)
            .unwrap();
        let next_resume = resume + chrono::Duration::days(4);
        service
            .clear_oauth_send_blocked(&account.id, next_resume, None)
            .unwrap();
        let super::super::Next::Job { job, .. } = service
            .outbox_step(&account.id, next_resume, None)
            .unwrap()
            .next
        else {
            panic!()
        };
        assert_eq!(job.item.attempts, 2);
        assert!(
            (job.retry_started_at - next_resume)
                .num_milliseconds()
                .abs()
                < 2
        );
    }
    #[test]
    fn shutdown_gates_late_plans_and_includes_retired_refresh_owners() {
        let (_dir, mut service, account, _) = fixture();
        let plan = service.sync_plan(&account.id).unwrap();
        let ProtocolCredential::ManagedOAuth2(old) = plan.login.credential else {
            panic!()
        };
        service
            .reauthorize_oauth(&account.id, 1, verified("stable-subject"), registration())
            .unwrap();
        let owners = service.oauth_managers_for_shutdown();
        assert!(owners.iter().any(|manager| Arc::ptr_eq(manager, &old)));
        assert!(service.sync_plan(&account.id).is_err());
    }
    #[test]
    fn recovered_connection_journal_invalidates_an_existing_oauth_manager() {
        let (_dir, mut service, account, _) = fixture();
        let plan = service.sync_plan(&account.id).unwrap();
        let ProtocolCredential::ManagedOAuth2(manager) = plan.login.credential else {
            panic!()
        };
        service.storage.db.execute_batch("CREATE TRIGGER fail_oauth_apply BEFORE UPDATE ON accounts BEGIN SELECT RAISE(FAIL, 'fixture write failure'); END;").unwrap();
        assert!(
            service
                .reauthorize_oauth(&account.id, 1, verified("stable-subject"), registration())
                .is_err()
        );
        assert!(manager.is_valid());
        assert_eq!(service.storage.journals().unwrap().len(), 1);
        service
            .storage
            .db
            .execute_batch("DROP TRIGGER fail_oauth_apply;")
            .unwrap();
        service.recover().unwrap();
        assert!(!manager.is_valid());
        assert_eq!(service.get(&account.id).unwrap().revision, 2);
    }
    #[test]
    fn normalization_precedes_mail_policy_and_arbitrary_mail_targets_are_rejected() {
        let mut request = request();
        request.config.email_address = "  lin@example.com  ".into();
        request
            .config
            .connection
            .imap_smtp_mut()
            .unwrap()
            .0
            .username
            .clear();
        request
            .config
            .connection
            .imap_smtp_mut()
            .unwrap()
            .1
            .username = "  ".into();
        normalize_oauth_request(&mut request).unwrap();
        assert_eq!(request.config.email_address, "lin@example.com");
        assert_eq!(
            request.config.connection.imap().unwrap().username,
            "lin@example.com"
        );
        let mut reg = registration();
        reg.mail_policy.imap_mut().login = crate::auth::MailLoginPolicy::Mailbox;
        reg.mail_policy.smtp_mut().login = crate::auth::MailLoginPolicy::Mailbox;
        assert!(
            reg.validate_mail_target(
                &request.config.email_address,
                request.config.connection.imap().unwrap(),
                request.config.connection.smtp().unwrap()
            )
            .is_ok()
        );
        for changed in [0, 1, 2, 3] {
            let mut config = request.config.connection.imap().unwrap().clone();
            match changed {
                0 => config.host = "attacker.invalid".into(),
                1 => config.port = 443,
                2 => config.tls = TlsMode::StartTls,
                _ => config.username = "attacker@example.com".into(),
            };
            assert!(
                reg.validate_mail_target(
                    &request.config.email_address,
                    &config,
                    request.config.connection.smtp().unwrap()
                )
                .is_err()
            );
        }
    }
    #[test]
    fn explicit_retry_restarts_budget_and_reports_authorization_resume() {
        let (_dir, mut service, account, _) = fixture();
        let now = chrono::Utc::now();
        let item = queued(&mut service, &account, now);
        let super::super::Next::Job { .. } =
            service.outbox_step(&account.id, now, None).unwrap().next
        else {
            panic!()
        };
        service
            .outbox_requeue(
                &item.id,
                now,
                &crate::send::types::OutboxError::reason("connect"),
                now,
            )
            .unwrap();
        let later = now + chrono::Duration::days(3);
        service
            .record_oauth_send_blocked(&account.id, "authorizationRequired", now)
            .unwrap();
        service.storage.retry_now(&item.id, later).unwrap();
        let changed = service
            .clear_oauth_send_blocked(&account.id, later, None)
            .unwrap();
        assert_eq!(changed.len(), 1);
        assert!(changed[0].item.error.is_none());
        let super::super::Next::Job { job, .. } =
            service.outbox_step(&account.id, later, None).unwrap().next
        else {
            panic!()
        };
        assert!((job.retry_started_at - later).num_milliseconds().abs() < 2);
    }

    #[tokio::test]
    async fn removal_retains_durable_cleanup_until_a_racing_rotation_finishes() {
        use crate::secrets::{SecretStore, SecretStoreError};
        use std::sync::{
            Condvar, Mutex,
            atomic::{AtomicBool, Ordering},
        };
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        struct RacingStore {
            inner: MemorySecrets,
            block: AtomicBool,
            delete_fails: AtomicBool,
            entered: tokio::sync::Notify,
            released: Mutex<bool>,
            release: Condvar,
        }
        impl SecretStore for RacingStore {
            fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
                self.inner.get(key)
            }
            fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
                if self.block.load(Ordering::SeqCst) {
                    self.entered.notify_one();
                    let mut released = self.released.lock().unwrap();
                    while !*released {
                        released = self.release.wait(released).unwrap();
                    }
                }
                self.inner.set(key, value)
            }
            fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
                if self.delete_fails.load(Ordering::SeqCst) {
                    Err(SecretStoreError::Unavailable)
                } else {
                    self.inner.delete(key)
                }
            }
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 8192];
            let count = stream.read(&mut request).await.unwrap();
            assert!(count > 0);
            let body = r#"{"access_token":"rotated-access","refresh_token":"rotated-refresh","expires_in":3600,"token_type":"Bearer","scope":"mail"}"#;
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(RacingStore {
            inner: MemorySecrets::default(),
            block: AtomicBool::new(false),
            delete_fails: AtomicBool::new(false),
            entered: tokio::sync::Notify::new(),
            released: Mutex::new(false),
            release: Condvar::new(),
        });
        let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();
        let mut reg = registration();
        reg.token_endpoint = format!("http://127.0.0.1:{port}/token").parse().unwrap();
        let mut authorization = verified("stable-subject");
        authorization.tokens.expires_at = 0;
        let account = service.create_oauth(request(), authorization, reg).unwrap();
        let key = service.storage.load(&account.id).unwrap().profiles[0]
            .secret_ref
            .clone();
        let plan = service.sync_plan(&account.id).unwrap();
        let ProtocolCredential::ManagedOAuth2(manager) = plan.login.credential else {
            panic!()
        };
        secrets.block.store(true, Ordering::SeqCst);
        let entered = secrets.entered.notified();
        let refreshing = manager.clone();
        let refresh = tokio::spawn(async move {
            refreshing
                .access_token(&crate::net::NetRoute::default())
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(3), entered)
            .await
            .unwrap();
        let removal = service
            .remove(RemoveAccountRequest {
                account_id: account.id.clone(),
                expected_revision: 1,
                confirm_authoritative_destroy: false,
            })
            .unwrap();
        assert!(removal.credentials_pending);
        assert!(service.storage.removed_secrets().unwrap().contains(&key));
        secrets.delete_fails.store(true, Ordering::SeqCst);
        *secrets.released.lock().unwrap() = true;
        secrets.release.notify_all();
        assert!(matches!(
            refresh.await.unwrap(),
            Err(crate::auth::OAuthError::Storage)
        ));
        manager.drain().await;
        assert!(
            secrets.get(&key).unwrap().is_some(),
            "failed compensation leaves key for durable retry"
        );
        assert!(service.storage.removed_secrets().unwrap().contains(&key));
        drop(service);
        secrets.block.store(false, Ordering::SeqCst);
        secrets.delete_fails.store(false, Ordering::SeqCst);
        let reopened = AccountService::open(dir.path(), secrets.clone()).unwrap();
        assert!(secrets.get(&key).unwrap().is_none());
        assert!(reopened.storage.removed_secrets().unwrap().is_empty());
        server.await.unwrap();
    }
    #[test]
    fn trusted_policy_rejects_coordinated_registration_and_binding_tampering() {
        for field in ["client_id", "registration_id"] {
            let (dir, service, account, secrets) = fixture();
            let snapshot = service.storage.load(&account.id).unwrap();
            let mut binding = snapshot.profiles[0].oauth.clone().unwrap();
            let mut registration = registration();
            if field == "client_id" {
                registration.client_id = "attacker-client".into();
                binding.client_id = registration.client_id.clone();
            } else {
                registration.registration_id = "attacker-registration".into();
                binding.client_registration_id = registration.registration_id.clone();
            }
            service
                .storage
                .db
                .execute(
                    "UPDATE oauth_client_registrations SET id=?1,configuration_json=?2",
                    rusqlite::params![
                        registration.registration_id,
                        crate::storage::encode(&registration).unwrap()
                    ],
                )
                .unwrap();
            service
                .storage
                .db
                .execute(
                    "UPDATE auth_profiles SET oauth_binding_json=?1 WHERE account_id=?2",
                    rusqlite::params![crate::storage::encode(&binding).unwrap(), account.id],
                )
                .unwrap();
            drop(service);
            let mut reopened = AccountService::open(dir.path(), secrets).unwrap();
            reopened.trust_test_oauth_policy(&self::registration());
            assert!(matches!(
                reopened.sync_plan(&account.id),
                Err(super::super::sync_plan::PlanError::CredentialUntrusted)
            ));
        }
    }
    #[test]
    fn mail_policy_rejects_coordinated_database_endpoint_and_trust_changes_with_cached_or_restarted_managers()
     {
        for protocol in ["imap", "smtp"] {
            for field in ["host", "port", "tls", "username"] {
                let (dir, service, account, secrets) = fixture();
                service.sync_plan(&account.id).unwrap();
                let mut snapshot = service.storage.load(&account.id).unwrap();
                let connection = if protocol == "imap" {
                    snapshot.account.connection.imap_smtp_mut().unwrap().0
                } else {
                    snapshot.account.connection.imap_smtp_mut().unwrap().1
                };
                match field {
                    "host" => connection.host = "attacker.invalid".into(),
                    "port" => connection.port = 443,
                    "tls" => connection.tls = TlsMode::StartTls,
                    _ => connection.username = "attacker@example.com".into(),
                }
                service.storage.db.execute("UPDATE mail_connections SET host=?3,port=?4,tls=?5,username=?6 WHERE account_id=?1 AND protocol=?2",rusqlite::params![account.id,protocol,connection.host,connection.port,if connection.tls==TlsMode::Implicit{"implicit"}else{"startTls"},connection.username]).unwrap();
                snapshot.profiles[0].trusted_endpoints = vec![
                    TrustEndpoint::mail("imap", snapshot.account.connection.imap().unwrap()),
                    TrustEndpoint::mail("smtp", snapshot.account.connection.smtp().unwrap()),
                ];
                service
                    .storage
                    .db
                    .execute(
                        "UPDATE auth_profiles SET trusted_endpoints_json=?1 WHERE account_id=?2",
                        rusqlite::params![
                            crate::storage::encode(&snapshot.profiles[0].trusted_endpoints)
                                .unwrap(),
                            account.id
                        ],
                    )
                    .unwrap();
                assert!(
                    matches!(
                        service.sync_plan(&account.id),
                        Err(super::super::sync_plan::PlanError::CredentialUntrusted)
                    ),
                    "cached {protocol}.{field}"
                );
                assert!(
                    matches!(
                        service.smtp_plan(&account.id),
                        Err(super::super::sync_plan::PlanError::CredentialUntrusted)
                    ),
                    "cached SMTP {protocol}.{field}"
                );
                drop(service);
                let mut reopened = AccountService::open(dir.path(), secrets).unwrap();
                reopened.trust_test_oauth_policy(&registration());
                assert!(
                    matches!(
                        reopened.sync_plan(&account.id),
                        Err(super::super::sync_plan::PlanError::CredentialUntrusted)
                    ),
                    "restart {protocol}.{field}"
                );
                assert!(
                    matches!(
                        reopened.smtp_plan(&account.id),
                        Err(super::super::sync_plan::PlanError::CredentialUntrusted)
                    ),
                    "restart SMTP {protocol}.{field}"
                );
            }
        }
    }

    #[test]
    fn update_route_works_for_oauth_and_default_route_updates_inherit_plans() {
        let (_dir, mut service, account, _secrets) = fixture();
        service.trust_test_oauth_policy(&registration());

        // Switch OAuth2 account to a custom proxy via update_route without breaking OAuth2 tokens.
        let custom = service
            .update_route(UpdateAccountRouteRequest {
                account_id: account.id.clone(),
                expected_revision: account.revision,
                route: route_input(json!({
                    "kind": "custom",
                    "proxyKind": "httpConnect",
                    "host": "127.0.0.1",
                    "port": 8080,
                    "dns": "proxy",
                    "imageProxyDns": true,
                    "confirmImageProxyDns": true,
                    "authentication": null
                })),
            })
            .unwrap();
        assert_eq!(custom.revision, account.revision + 1);
        assert_eq!(custom.route_revision, account.route_revision + 1);
        assert!(matches!(
            service.sync_plan(&account.id).unwrap().route.proxy,
            Some(crate::net::ProxyRoute {
                kind: ProxyKind::HttpConnect,
                port: 8080,
                ..
            })
        ));
        let custom_img = service.image_route(&account.id).unwrap();
        assert!(custom_img.proxy.is_some());
        assert!(custom_img.image_proxy_dns);

        // Switch back to Inherit, then update the global default route and verify revision + resolved plans.
        let inherited = service
            .update_route(UpdateAccountRouteRequest {
                account_id: custom.id.clone(),
                expected_revision: custom.revision,
                route: route_input(json!({ "kind": "inherit" })),
            })
            .unwrap();
        let rev_before = service.default_route_revision();
        assert_eq!(inherited.default_route_revision, Some(rev_before));
        assert!(service.sync_plan(&account.id).unwrap().route.system_proxy);

        let changed = service.set_default_route(crate::settings::DefaultNetworkRoute::Custom {
            proxy_kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: 1080,
            username: String::new(),
            image_proxy_dns: true,
        });
        assert!(changed);
        let rev_after = service.default_route_revision();
        assert!(rev_after > rev_before);
        assert_eq!(
            service.get(&account.id).unwrap().default_route_revision,
            Some(rev_after)
        );
        let plan_route = service.sync_plan(&account.id).unwrap().route;
        assert!(!plan_route.system_proxy);
        assert_eq!(plan_route.proxy.as_ref().map(|p| p.port), Some(1080));
        let img_route = service.image_route(&account.id).unwrap();
        assert!(img_route.proxy.is_some());
        assert!(img_route.image_proxy_dns);
    }

    /// A Graph account has no SMTP endpoint. Its admission must check the
    /// Graph grant, not report an SMTP plan failure as an expired sign-in that
    /// would keep every message queued for good.
    #[test]
    fn graph_account_send_admission_checks_the_graph_grant() {
        use crate::accounts::SendAdmission;
        use crate::auth::{GrantBinding, VerifiedAuthorization};
        let registration = crate::providers::oauth::lookup("microsoft-personal")
            .unwrap()
            .registration()
            .clone();
        let request = create_request(
            &registration,
            "lin@hotmail.com",
            route_input(json!({"kind":"inherit"})),
            new_id(),
            profile(),
        );
        let authorization = VerifiedAuthorization {
            binding: GrantBinding {
                provider_id: registration.id.clone(),
                issuer: "https://login.microsoftonline.com/t/v2.0".into(),
                client_registration_id: registration.registration_id.clone(),
                client_id: registration.client_id.clone(),
                subject: "t/o".into(),
                mailbox: "lin@hotmail.com".into(),
                grant_id: new_id(),
                generation: 1,
                resource: registration.resource.clone(),
                scopes: registration.scopes.clone(),
            },
            tokens: TokenSet {
                access_token: SecretValue::new("access".into()),
                refresh_token: Some(SecretValue::new("refresh".into())),
                expires_at: u64::MAX,
                target: None,
                scopes: registration.scopes.clone(),
                client_secret: None,
            },
        };
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();
        let account = service
            .create_oauth(request, authorization, registration)
            .unwrap();
        assert!(account.connection.is_graph());
        assert!(account.connection.smtp().is_err());
        let now = chrono::Utc::now();
        queued(&mut service, &account, now);
        assert!(matches!(
            service.oauth_send_admission(&account.id, now).unwrap(),
            SendAdmission::Ready { revision: 1, .. }
        ));
        // A grant that is really gone still asks for reauthorization.
        let key = service.storage.load(&account.id).unwrap().profiles[0]
            .secret_ref
            .clone();
        service.invalidate_oauth_refs(std::slice::from_ref(&key));
        secrets.delete(&key).unwrap();
        assert!(matches!(
            service.oauth_send_admission(&account.id, now).unwrap(),
            SendAdmission::Blocked("authorizationRequired")
        ));
    }

    #[test]
    fn registration_policy_validates_mobile_redirect_uri() {
        let policy = crate::providers::oauth::lookup("microsoft-personal")
            .unwrap()
            .registration()
            .clone();
        assert!(policy.mobile_redirect_uri.is_some());
        assert!(registration_matches_policy(&policy, &policy));

        // Legacy persisted rows created before `mobile_redirect_uri` existed
        // deserialize it as `None` and remain valid.
        let mut legacy = policy.clone();
        legacy.mobile_redirect_uri = None;
        assert!(registration_matches_policy(&legacy, &policy));

        // Any tampered non-`None` redirect URI must be rejected.
        let mut tampered = policy.clone();
        tampered.mobile_redirect_uri = Some("evil://oauth/callback".into());
        assert!(!registration_matches_policy(&tampered, &policy));
    }
}
