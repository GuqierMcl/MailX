mod action_items;
mod archives;
mod assistant_chats;
mod attachments;
pub(crate) use attachments::inline_image_supported;
mod alias_smtp;
pub mod backend;
pub(crate) mod bodies;
pub(crate) mod contacts;
mod deletions;
pub(crate) mod draft_connection;
mod drafts;
pub(crate) mod ews;
pub(crate) mod graph;
pub(crate) mod icon;
mod identities;
mod moves;
pub(crate) mod oauth;
pub(crate) mod oauth_sessions;
mod offline;
mod openpgp;
mod openpgp_send;
pub(crate) mod outbox;
mod read_pool;
pub(crate) use read_pool::{DEFAULT_READ_POOL_SIZE, ReadServiceGuard, ReadServicePool};
pub(crate) mod received_as;
mod removal;
pub(crate) mod sent_copies;
mod signatures;
mod snoozes;
mod templates;
mod translations;
pub(crate) use drafts::{DraftSource, ReplyDraftOverrides, SourceMessage, local_offset};
pub(crate) use outbox::{Next, SendAdmission};
#[cfg(any(test, feature = "test-support"))]
mod body_fixture;
pub(crate) mod messages;
pub(crate) mod model;
pub(crate) mod pop3;
pub(crate) mod sync_plan;
pub mod types;

use crate::{
    AppError, ErrorCode,
    secrets::{SecretStore, SecretValue},
    storage::{Storage, encode, proxy_endpoint},
};
use model::*;
use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};
use types::*;
use uuid::Uuid;

/// Locks the shared service. A panic while another caller held the lock
/// poisons it, and failing every later call would leave mail unreadable until
/// a restart. The service keeps its state in the database, where an
/// interrupted transaction rolls back, so it is safe to use again: roll back
/// anything still open, clear the poison and carry on. The panic itself is
/// already in the diagnostic log.
pub(crate) fn lock_service(service: &Mutex<AccountService>) -> MutexGuard<'_, AccountService> {
    service.lock().unwrap_or_else(|poisoned| {
        let guard = poisoned.into_inner();
        guard.storage.end_interrupted_transaction();
        service.clear_poison();
        guard
    })
}

type OAuthManagers =
    Arc<std::sync::Mutex<std::collections::HashMap<String, Arc<crate::auth::TokenManager>>>>;
type OAuthRegistrations =
    Arc<std::sync::RwLock<std::collections::HashMap<String, crate::auth::ProviderRegistration>>>;
type RetiredOAuthManagers = Arc<std::sync::Mutex<Vec<(String, Arc<crate::auth::TokenManager>)>>>;
#[cfg(test)]
type TrustedOAuthTestProviders =
    Arc<std::sync::RwLock<std::collections::HashMap<String, oauth::TestProviderPolicy>>>;

#[derive(Clone, Debug)]
struct DefaultRouteState {
    route: crate::settings::DefaultNetworkRoute,
    revision: u32,
}

impl Default for DefaultRouteState {
    fn default() -> Self {
        Self {
            route: crate::settings::DefaultNetworkRoute::default(),
            revision: 1,
        }
    }
}

/// Synchronous application service. Hosts must run it off their UI/event thread.
/// Opening owns the data-directory lock until this service is dropped.
pub struct AccountService {
    storage: Storage,
    pub(crate) diagnostics: crate::diagnostics::SharedDiagnosticSink,
    sync_events: Option<std::sync::Weak<dyn crate::events::EventSink>>,
    secrets: Arc<dyn SecretStore>,
    default_route: Arc<std::sync::RwLock<DefaultRouteState>>,
    archive_policy: Arc<std::sync::RwLock<crate::settings::ArchivePolicy>>,
    oauth_managers: OAuthManagers,
    oauth_registrations: OAuthRegistrations,
    retired_oauth_managers: RetiredOAuthManagers,
    oauth_shutdown: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) sign_ins: Arc<crate::sync::sign_in::SignInGates>,
    #[cfg(test)]
    trusted_oauth_test_providers: TrustedOAuthTestProviders,
}

impl AccountService {
    pub(crate) fn storage(&self) -> &Storage {
        &self.storage
    }

    pub(crate) fn storage_mut(&mut self) -> &mut Storage {
        &mut self.storage
    }

    pub fn open(path: &Path, secrets: Arc<dyn SecretStore>) -> Result<Self, AppError> {
        Self::open_with(path, secrets, None, None, None)
    }

    pub(crate) fn open_with(
        path: &Path,
        secrets: Arc<dyn SecretStore>,
        database_binding: Option<uuid::Uuid>,
        diagnostics: Option<crate::diagnostics::DiagnosticSink>,
        on_migration_progress: Option<&dyn Fn(crate::MigrationProgress)>,
    ) -> Result<Self, AppError> {
        let storage =
            Storage::open_with(path, database_binding, diagnostics, on_migration_progress)?;
        let diagnostics = storage.diagnostics.clone();
        let mut service = Self {
            storage,
            diagnostics,
            sync_events: None,
            secrets,
            default_route: Arc::new(std::sync::RwLock::new(DefaultRouteState::default())),
            archive_policy: Arc::new(std::sync::RwLock::new(
                crate::settings::ArchivePolicy::default(),
            )),
            oauth_managers: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            oauth_registrations: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
            retired_oauth_managers: Arc::new(std::sync::Mutex::new(Vec::new())),
            oauth_shutdown: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            sign_ins: Arc::default(),
            #[cfg(test)]
            trusted_oauth_test_providers: Arc::new(std::sync::RwLock::new(
                std::collections::HashMap::new(),
            )),
        };
        service.recover().inspect_err(|err| {
            if let Some(sink) = service.diagnostics.get() {
                sink(crate::diagnostics::DiagnosticEvent::StartupStageFailure {
                    stage: crate::diagnostics::StartupFailureStage::RecoverAccountJournals,
                    code: err.code,
                    cause: Some(crate::diagnostics::StorageDiagnosticCause::from_app_error(
                        err,
                    )),
                    sqlite_extended_code: None,
                });
            }
        })?;
        // POP3 has no folder commands, so its container is repaired before any
        // worker can look at the account.
        service
            .storage
            .ensure_pop3_containers()
            .inspect_err(|err| {
                if let Some(sink) = service.diagnostics.get() {
                    sink(crate::diagnostics::DiagnosticEvent::StartupStageFailure {
                        stage: crate::diagnostics::StartupFailureStage::EnsurePop3Containers,
                        code: err.code,
                        cause: Some(crate::diagnostics::StorageDiagnosticCause::from_app_error(
                            err,
                        )),
                        sqlite_extended_code: None,
                    });
                }
            })?;
        Ok(service)
    }

    pub(crate) fn checkpoint_for_shutdown(&self) {
        self.storage.checkpoint_for_shutdown();
    }

    pub(crate) fn open_read_only_sibling(path: &Path, primary: &Self) -> Result<Self, AppError> {
        Ok(Self {
            storage: primary.storage.open_read_only_sibling(path)?,
            diagnostics: primary.diagnostics.clone(),
            sync_events: None,
            secrets: primary.secrets.clone(),
            default_route: primary.default_route.clone(),
            archive_policy: primary.archive_policy.clone(),
            oauth_managers: primary.oauth_managers.clone(),
            oauth_registrations: primary.oauth_registrations.clone(),
            retired_oauth_managers: primary.retired_oauth_managers.clone(),
            oauth_shutdown: primary.oauth_shutdown.clone(),
            sign_ins: primary.sign_ins.clone(),
            #[cfg(test)]
            trusted_oauth_test_providers: primary.trusted_oauth_test_providers.clone(),
        })
    }

    pub(crate) fn default_route(&self) -> crate::settings::DefaultNetworkRoute {
        self.default_route
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .route
            .clone()
    }

    pub(crate) fn default_route_revision(&self) -> u32 {
        self.default_route
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .revision
    }

    /// Updates the global default route used by `RouteConfig::Inherit` accounts.
    /// Returns `true` when the route actually changed (advancing `default_route_revision`).
    pub fn set_default_route(&self, route: crate::settings::DefaultNetworkRoute) -> bool {
        let mut state = self
            .default_route
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.route == route {
            return false;
        }
        state.route = route;
        state.revision = state.revision.saturating_add(1);
        true
    }

    pub(crate) fn archive_policy_handle(
        &self,
    ) -> Arc<std::sync::RwLock<crate::settings::ArchivePolicy>> {
        self.archive_policy.clone()
    }

    pub(crate) fn archive_policy(&self) -> crate::settings::ArchivePolicy {
        self.archive_policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(crate) fn set_archive_policy(&self, policy: crate::settings::ArchivePolicy) {
        let mut guard = self
            .archive_policy
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = policy;
    }

    /// Advances `default_route_revision` (for example after changing the global proxy password).
    pub(crate) fn bump_default_route_revision(&self) {
        let mut state = self
            .default_route
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.revision = state.revision.saturating_add(1);
    }

    /// Resolves the active application default route into a `NetRoute`.
    /// When a custom proxy username is configured, the password must be present
    /// in `SecretStore` or `PlanError::CredentialMissing` is returned.
    pub(crate) fn resolve_default_net_route(
        &self,
        for_images: bool,
    ) -> Result<crate::net::NetRoute, sync_plan::PlanError> {
        let route = self.default_route();
        let password = if route.needs_password() {
            let value = self
                .secrets
                .get(crate::settings::NETWORK_PROXY_PASSWORD_SECRET)?
                .ok_or(sync_plan::PlanError::CredentialMissing)?;
            Some(value)
        } else {
            None
        };
        Ok(route.net_route(password, for_images))
    }

    pub(crate) fn resolve_default_net_route_app(
        &self,
        for_images: bool,
    ) -> Result<crate::net::NetRoute, AppError> {
        self.resolve_default_net_route(for_images)
            .map_err(|error| match error {
                sync_plan::PlanError::CredentialMissing => AppError::new(ErrorCode::SecretMissing),
                sync_plan::PlanError::Account(app) => app,
                _ => AppError::new(ErrorCode::Internal),
            })
    }

    /// Ensures the on-demand local container exists and returns its account id.
    pub fn ensure_local_account(&mut self) -> Result<String, AppError> {
        self.storage.ensure_local_account()
    }

    pub(crate) fn set_diagnostics(&mut self, sink: Option<crate::diagnostics::DiagnosticSink>) {
        self.storage.set_diagnostics(sink);
    }

    pub(crate) fn set_sync_events(&mut self, events: &crate::events::Events) {
        self.sync_events = Some(Arc::downgrade(events));
    }

    pub(crate) fn notify_synced_notification_rules_changed(&self) {
        if let Some(events) = self.sync_events.as_ref().and_then(std::sync::Weak::upgrade) {
            events.on_synced_notification_rules_changed();
        }
    }

    pub(crate) fn prune_retired_blobs(
        &mut self,
        min_age_secs: i64,
        limit: usize,
    ) -> Result<usize, AppError> {
        self.storage.prune_retired_blobs(min_age_secs, limit)
    }

    pub fn list(&self) -> Result<Vec<Account>, AppError> {
        self.storage
            .account_ids()?
            .iter()
            .map(|id| self.get(id))
            .collect()
    }

    pub(crate) fn identities(&self) -> Result<Vec<AccountIdentity>, AppError> {
        self.storage.account_identities()
    }

    /// Durable version only; local readers never need the credential store.
    pub(crate) fn revision(&self, id: &str) -> Result<u32, AppError> {
        validate_uuid(id, "accountId")?;
        self.storage.account_revision(id)
    }

    pub(crate) fn email_address(&self, id: &str) -> Result<String, AppError> {
        validate_uuid(id, "accountId")?;
        self.storage.account_address(id)
    }

    pub(crate) fn account_capabilities(
        &self,
        id: &str,
    ) -> Result<backend::BackendCapabilities, AppError> {
        self.storage.account_capabilities(id)
    }

    #[cfg(test)]
    pub(crate) fn set_test_backend(&mut self, id: &str, backend: backend::MailBackend) {
        self.storage.set_test_backend(id, backend);
    }

    #[cfg(test)]
    pub(crate) fn set_test_capabilities(
        &mut self,
        id: &str,
        capabilities: backend::BackendCapabilities,
    ) {
        self.storage.set_test_capabilities(id, capabilities);
    }

    pub fn get(&self, id: &str) -> Result<Account, AppError> {
        validate_uuid(id, "accountId")?;
        let snapshot = self.storage.load(id)?;
        // Read only presence from the backend; never return its value or reference.
        let mut account = snapshot.account;
        match &mut account.authentication {
            AccountAuthenticationSummary::Password(auth) => {
                for summary in [&mut auth.imap, &mut auth.smtp] {
                    let profile = snapshot
                        .profiles
                        .iter()
                        .find(|p| p.id == summary.id)
                        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                    summary.password_configured = self.secrets.get(&profile.secret_ref)?.is_some();
                }
            }
            AccountAuthenticationSummary::EwsNtlm(auth) => {
                let profile = snapshot
                    .profiles
                    .iter()
                    .find(|p| p.id == auth.credential.id)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                auth.credential.password_configured =
                    self.secrets.get(&profile.secret_ref)?.is_some();
            }
            AccountAuthenticationSummary::OAuth2(auth) => {
                for summary in [&mut auth.imap, &mut auth.smtp] {
                    let profile = snapshot
                        .profiles
                        .iter()
                        .find(|p| p.id == summary.id)
                        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                    let needs_client_secret = profile.oauth.as_ref().is_some_and(|binding| {
                        crate::providers::oauth::registration_requires_client_secret(
                            &binding.provider_id,
                            &binding.client_registration_id,
                            &binding.client_id,
                        )
                    });
                    let stored = self.secrets.get(&profile.secret_ref)?;
                    let decoded = stored
                        .as_ref()
                        .and_then(|value| crate::auth::TokenSet::decode_secret(value).ok());
                    let has_client_secret = !needs_client_secret
                        || decoded
                            .as_ref()
                            .is_some_and(|tokens| tokens.client_secret.is_some());
                    summary.credential_configured = stored.is_some() && has_client_secret;
                    let revoked = decoded.is_none_or(|tokens| tokens.refresh_token.is_none())
                        || !has_client_secret;
                    let manager_revoked = self
                        .oauth_managers
                        .lock()
                        .ok()
                        .and_then(|managers| {
                            managers
                                .get(&profile.secret_ref)
                                .map(|manager| manager.needs_reauthorization())
                        })
                        .unwrap_or(false);
                    if revoked || manager_revoked {
                        auth.state = OAuthAuthenticationState::NeedsReauthorization;
                    }
                }
            }
            AccountAuthenticationSummary::Local => {}
            AccountAuthenticationSummary::Pop3(auth) => {
                let profile = snapshot
                    .profiles
                    .iter()
                    .find(|p| p.id == auth.pop3.id)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                auth.pop3.credential_configured = self.secrets.get(&profile.secret_ref)?.is_some();
                if let Some(smtp) = &mut auth.smtp {
                    let profile = snapshot
                        .profiles
                        .iter()
                        .find(|p| p.id == smtp.id)
                        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                    smtp.credential_configured = self.secrets.get(&profile.secret_ref)?.is_some();
                }
            }
        }
        if matches!(account.route, RouteConfig::Inherit) {
            account.default_route_revision = Some(self.default_route_revision());
        }
        if let RouteConfig::Custom {
            authentication: Some(auth),
            ..
        } = &mut account.route
        {
            auth.password_configured = if let Some(secret) = snapshot.proxy_secret {
                self.secrets.get(&secret.secret_ref)?.is_some()
            } else {
                false
            };
        }
        Ok(account)
    }

    pub fn create(&mut self, request: CreateAccountRequest) -> Result<Account, AppError> {
        validate_uuid(&request.request_id, "requestId")?;
        let (mut profile, mut connection) = request.config.split();
        validate_connection(&mut connection)?;
        validate_profile(&mut profile)?;
        validate_create_secrets(&connection)?;
        if self
            .storage
            .create_request_was_removed(&request.request_id)?
        {
            return Err(AppError::new(ErrorCode::IdempotencyConflict));
        }
        self.recover()?;
        let canonical = canonical_config(&profile, &connection)?;
        if let Some((id, saved)) = self.storage.create_request(&request.request_id)? {
            let snapshot = self.storage.load(&id)?;
            // A historical request cannot be replayed against later account edits.
            if saved != canonical
                || snapshot.account.revision != 1
                || !self.matches_secrets(&snapshot, &connection)?
            {
                return Err(AppError::new(ErrorCode::IdempotencyConflict));
            }
            return self.get(&id);
        }
        let (snapshot, writes) = self.build(connection, profile, None)?;
        let journal = Journal {
            id: new_id(),
            expected_revision: None,
            new_refs: writes.iter().map(|w| w.0.clone()).collect(),
            retired_refs: vec![],
            snapshot: snapshot.into(),
            create_request: Some((request.request_id, canonical)),
            applied: false,
        };
        self.commit(journal, writes)
    }

    /// Replaces the connection settings and advances `revision`; callers must
    /// restart sync so no connection made under the old settings survives.
    pub fn update_connection(
        &mut self,
        mut request: UpdateConnectionRequest,
    ) -> Result<Account, AppError> {
        validate_uuid(&request.account_id, "accountId")?;
        if !matches!(
            request.connection.authentication,
            AuthenticationInput::Password { .. }
        ) {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        validate_connection(&mut request.connection)?;
        self.recover()?;
        let old = self.storage.load(&request.account_id)?;
        if old.account.revision != request.expected_revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let profile = AccountProfileInput {
            display_name: old.account.display_name.clone(),
            color: old.account.color.clone(),
            sender_name: old.account.sender_name.clone(),
            use_provider_icon: old.account.use_provider_icon,
            sync_window: old.account.sync_window,
            sync_interval: old.account.sync_interval,
            offline_window: old.account.offline_window,
        };
        let (mut snapshot, writes) = self.build(request.connection, profile, Some(&old))?;
        snapshot.local_folder_source_policy = request.local_folder_source_policy;
        snapshot.confirm_authoritative_destroy = request.confirm_authoritative_destroy;
        let source_changed = old.account.mailbox_source_id != snapshot.account.mailbox_source_id;
        // The first-sync stamp is a record of a completed round, not input, so
        // validation drops it. Report what storage actually keeps: the same
        // save writes it back untouched, and only a new mailbox source clears
        // it. Otherwise a settings save would make the spent one-time option
        // look available again.
        if let MailConnection::Pop3 { pop3, .. } = &mut snapshot.account.connection {
            pop3.initial_sync_completed_at = if source_changed {
                None
            } else {
                self.storage
                    .pop3_connection(&request.account_id)?
                    .and_then(|stored| stored.pop3.initial_sync_completed_at)
            };
        }
        if source_changed {
            self.storage.check_source_switch_guard(
                &old.account.id,
                &old.account.mailbox_source_id,
                request.local_folder_source_policy,
                request.confirm_authoritative_destroy,
            )?;
        }
        let current_refs = snapshot.refs();
        let journal = Journal {
            id: new_id(),
            expected_revision: Some(request.expected_revision),
            new_refs: writes.iter().map(|w| w.0.clone()).collect(),
            retired_refs: old
                .refs()
                .into_iter()
                .filter(|key| !current_refs.contains(key))
                .collect(),
            snapshot: snapshot.into(),
            create_request: None,
            applied: false,
        };
        self.commit(journal, writes)
    }

    /// Replaces the profile. `revision` stays put, so running sync work is not
    /// invalidated, and no credential is changed.
    pub fn update_profile(
        &mut self,
        mut request: UpdateProfileRequest,
    ) -> Result<Account, AppError> {
        validate_uuid(&request.account_id, "accountId")?;
        validate_profile(&mut request.profile)?;
        // Finish any interrupted connection commit first so it cannot later
        // replace this account row.
        self.recover()?;
        self.storage
            .update_profile(&request.account_id, &request.profile, &now())?;
        self.get(&request.account_id)
    }

    /// Sets or clears an account's custom icon (preset vector icon, emoji, or
    /// normalized BlobStore image). `revision` stays put and no credential changes.
    pub fn set_icon(&mut self, request: SetAccountIconRequest) -> Result<Account, AppError> {
        validate_uuid(&request.account_id, "accountId")?;
        self.recover()?;
        // Verify the account exists before writing any blob to disk.
        self.get(&request.account_id)?;
        let (icon, blob_size) = match request.icon {
            None => (None, None),
            Some(AccountIconInput::Preset { id }) => {
                let valid = icon::validate_preset_id(&id)?;
                (Some(AccountIcon::Preset { id: valid }), None)
            }
            Some(AccountIconInput::Emoji { value }) => {
                let valid = icon::validate_emoji(&value)?;
                (Some(AccountIcon::Emoji { value: valid }), None)
            }
            Some(AccountIconInput::Upload { data_base64 }) => {
                let (bytes, mime_type) = icon::normalize_uploaded_icon_base64(&data_base64)?;
                let stored = self.storage.blobs.put(&bytes)?;
                (
                    Some(AccountIcon::Custom {
                        hash: stored.sha256,
                        mime_type: mime_type.to_owned(),
                    }),
                    Some(stored.size),
                )
            }
        };
        self.storage
            .set_account_icon(&request.account_id, icon.as_ref(), blob_size, &now())?;
        self.get(&request.account_id)
    }

    /// Reads the normalized custom icon bytes for an account, or `None` if the
    /// account does not use a custom uploaded image.
    pub fn get_icon(&self, account_id: &str) -> Result<Option<AccountCustomIconData>, AppError> {
        validate_uuid(account_id, "accountId")?;
        self.storage.get_account_icon(account_id)
    }

    /// Replaces only the network route of a non-local account (IMAP/SMTP, OAuth2,
    /// POP3 or EWS) without touching mail credentials or endpoints. Advances
    /// `revision` and `route_revision`; callers must restart workers.
    pub fn update_route(
        &mut self,
        mut request: UpdateAccountRouteRequest,
    ) -> Result<Account, AppError> {
        validate_uuid(&request.account_id, "accountId")?;
        validate_route(&mut request.route)?;
        self.recover()?;
        let old = self.storage.load(&request.account_id)?;
        if matches!(old.account.connection, MailConnection::Local { .. })
            || matches!(
                old.account.authentication,
                AccountAuthenticationSummary::Local
            )
        {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        if old.account.revision != request.expected_revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let mut writes = vec![];
        let (route, proxy_secret) =
            self.build_route(&old.account.id, request.route, Some(&old), &mut writes)?;
        let route_changed = old.account.route != route
            || old.proxy_secret.as_ref().map(|v| &v.secret_ref)
                != proxy_secret.as_ref().map(|v| &v.secret_ref)
            || old.proxy_secret.as_ref().map(|v| v.generation)
                != proxy_secret.as_ref().map(|v| v.generation)
            || !writes.is_empty();
        let route_revision = if route_changed {
            next_version(old.account.route_revision)?
        } else {
            old.account.route_revision
        };
        let mut account = old.account.clone();
        account.revision = next_version(old.account.revision)?;
        account.default_route_revision =
            matches!(route, RouteConfig::Inherit).then_some(self.default_route_revision());
        account.route = route;
        account.route_revision = route_revision;
        account.updated_at = now();
        let snapshot = Snapshot {
            account,
            profiles: old.profiles.clone(),
            proxy_secret,
            graph_base_url: old.graph_base_url.clone(),
            local_folder_source_policy: LocalFolderSourcePolicy::default(),
            confirm_authoritative_destroy: false,
        };
        let current_refs = snapshot.refs();
        let journal = Journal {
            id: new_id(),
            expected_revision: Some(request.expected_revision),
            new_refs: writes.iter().map(|w| w.0.clone()).collect(),
            retired_refs: old
                .refs()
                .into_iter()
                .filter(|key| !current_refs.contains(key))
                .collect(),
            snapshot: snapshot.into(),
            create_request: None,
            applied: false,
        };
        self.commit(journal, writes)?;
        self.get(&request.account_id)
    }

    fn commit(
        &mut self,
        journal: Journal,
        writes: Vec<(String, SecretValue)>,
    ) -> Result<Account, AppError> {
        self.commit_credentials(&journal, writes)?;
        match journal.snapshot {
            CredentialSnapshot::Account(snapshot) => Ok(snapshot.account),
            CredentialSnapshot::Alias(_) => Err(AppError::new(ErrorCode::Internal)),
        }
    }

    fn commit_credentials(
        &mut self,
        journal: &Journal,
        writes: Vec<(String, SecretValue)>,
    ) -> Result<(), AppError> {
        // The intent is durable before a new credential can become orphaned.
        self.storage.prepare(journal)?;
        for (key, value) in writes {
            self.secrets.set(&key, &value)?;
        }
        // Confirm every referenced credential exists before confirming the config.
        for key in journal.snapshot.refs() {
            if self.secrets.get(&key)?.is_none() {
                return Err(AppError::new(ErrorCode::SecretMissing));
            }
        }
        self.storage.apply(journal)?;
        self.invalidate_oauth_refs(&journal.retired_refs);
        // Cleanup failures are safe to defer: the committed new configuration is
        // already durable and a retained journal will retry old, unreferenced keys.
        self.cleanup(journal).ok();
        Ok(())
    }

    fn recover(&mut self) -> Result<(), AppError> {
        // A locked host store must never resurrect an account whose removal
        // already committed, or prevent opening its remaining local data.
        self.cleanup_removed_secrets().ok();
        for mut journal in self.storage.journals()? {
            if journal.applied {
                self.cleanup(&journal).ok();
                continue;
            }
            let current_revision =
                match self.storage.account_revision(journal.snapshot.account_id()) {
                    Ok(revision) => Some(revision),
                    Err(error) if error.code == ErrorCode::NotFound => None,
                    Err(error) => return Err(error),
                };
            // Collect availability before deciding anything: errors must not be
            // mistaken for absent secrets or lead to destructive cleanup.
            let mut complete = true;
            for key in journal.snapshot.refs() {
                if self.secrets.get(&key)?.is_none() {
                    complete = false;
                }
            }
            if complete && current_revision == journal.expected_revision {
                self.storage.apply(&journal)?;
                self.invalidate_oauth_refs(&journal.retired_refs);
                journal.applied = true;
                self.cleanup(&journal).ok();
            } else {
                for key in &journal.new_refs {
                    if !self.storage.is_referenced(key)? {
                        self.secrets.delete(key)?;
                    }
                }
                self.storage.remove_journal(&journal.id)?;
            }
        }
        Ok(())
    }

    fn cleanup(&self, journal: &Journal) -> Result<(), AppError> {
        for key in &journal.retired_refs {
            if self.oauth_cleanup_pending(key) {
                return Err(AppError::new(ErrorCode::SecretStoreUnavailable));
            }
            if !self.storage.is_referenced(key)? {
                self.secrets.delete(key)?;
            }
        }
        self.storage.remove_journal(&journal.id)
    }

    fn build(
        &self,
        config: ConnectionInput,
        profile: AccountProfileInput,
        old: Option<&Snapshot>,
    ) -> Result<(Snapshot, Vec<(String, SecretValue)>), AppError> {
        let id = old.map(|s| s.account.id.clone()).unwrap_or_else(new_id);
        let target_backend = config.connection.backend();
        if old.is_some_and(|old| old.account.connection.backend() != target_backend) {
            return Err(AppError::validation("backend"));
        }
        let (receive_endpoint, smtp_endpoint) = match &config.connection {
            MailConnection::ImapSmtp { imap, smtp } => (
                TrustEndpoint::mail("imap", imap),
                Some(TrustEndpoint::mail("smtp", smtp)),
            ),
            MailConnection::Ews { ews, .. } => (TrustEndpoint::ews(ews)?, None),
            MailConnection::Pop3 { pop3, smtp, .. } => (
                TrustEndpoint::pop3(pop3),
                smtp.as_ref().map(|smtp| TrustEndpoint::mail("smtp", smtp)),
            ),
            MailConnection::Graph { .. } | MailConnection::Local { .. } => {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
        };
        let old_imap = old.and_then(|s| s.profile(&s.account.authentication.receive().id));
        let old_smtp = old.and_then(|s| s.profile(&s.account.authentication.submit().id));
        let mut writes = vec![];
        let AuthenticationInput::Password { credentials } = config.authentication else {
            return Err(AppError::new(ErrorCode::Unsupported));
        };
        let (profiles, authentication) = match credentials {
            PasswordAuthenticationInput::Shared { password } => {
                let endpoints = match target_backend {
                    backend::MailBackend::Ews => vec![receive_endpoint.clone()],
                    backend::MailBackend::ImapSmtp => vec![
                        receive_endpoint.clone(),
                        smtp_endpoint
                            .clone()
                            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?,
                    ],
                    backend::MailBackend::Pop3
                    | backend::MailBackend::Graph
                    | backend::MailBackend::Local => {
                        return Err(AppError::new(ErrorCode::Unsupported));
                    }
                };
                let profile =
                    self.build_profile(&id, old_imap, password, &endpoints, false, &mut writes)?;
                let authentication = match target_backend {
                    backend::MailBackend::Ews => {
                        AccountAuthenticationSummary::EwsNtlm(EwsAuthenticationSummary {
                            credential: profile.summary(&receive_endpoint),
                        })
                    }
                    backend::MailBackend::ImapSmtp => {
                        let smtp = smtp_endpoint
                            .as_ref()
                            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                        AccountAuthenticationSummary::Password(PasswordAuthenticationSummary {
                            mode: AuthenticationMode::Shared,
                            imap: profile.summary(&receive_endpoint),
                            smtp: profile.summary(smtp),
                        })
                    }
                    backend::MailBackend::Pop3
                    | backend::MailBackend::Graph
                    | backend::MailBackend::Local => {
                        return Err(AppError::new(ErrorCode::Unsupported));
                    }
                };
                (vec![profile], authentication)
            }
            PasswordAuthenticationInput::Separate {
                imap_password,
                smtp_password,
            } => {
                let smtp_endpoint = smtp_endpoint
                    .as_ref()
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                let imap = self.build_profile(
                    &id,
                    old_imap,
                    imap_password,
                    std::slice::from_ref(&receive_endpoint),
                    false,
                    &mut writes,
                )?;
                let copy = old_imap.zip(old_smtp).is_some_and(|(a, b)| a.id == b.id);
                let smtp = self.build_profile(
                    &id,
                    old_smtp,
                    smtp_password,
                    std::slice::from_ref(smtp_endpoint),
                    copy,
                    &mut writes,
                )?;
                let authentication =
                    AccountAuthenticationSummary::Password(PasswordAuthenticationSummary {
                        mode: AuthenticationMode::Separate,
                        imap: imap.summary(&receive_endpoint),
                        smtp: smtp.summary(smtp_endpoint),
                    });
                (vec![imap, smtp], authentication)
            }
            PasswordAuthenticationInput::Pop3 {
                password,
                smtp_password,
            } => {
                let pop3 = self.build_profile(
                    &id,
                    old_imap,
                    password,
                    std::slice::from_ref(&receive_endpoint),
                    false,
                    &mut writes,
                )?;
                let smtp = match (smtp_endpoint, smtp_password) {
                    (Some(endpoint), Some(update)) => Some((
                        self.build_profile(
                            &id,
                            old_smtp,
                            update,
                            std::slice::from_ref(&endpoint),
                            false,
                            &mut writes,
                        )?,
                        endpoint,
                    )),
                    (None, None) => None,
                    _ => return Err(AppError::validation("authentication")),
                };
                let authentication =
                    AccountAuthenticationSummary::Pop3(Pop3AuthenticationSummary {
                        pop3: pop3.protocol_summary(&receive_endpoint),
                        smtp: smtp
                            .as_ref()
                            .map(|(profile, endpoint)| profile.protocol_summary(endpoint)),
                    });
                let mut profiles = vec![pop3];
                profiles.extend(smtp.map(|(profile, _)| profile));
                (profiles, authentication)
            }
        };
        let (route, proxy_secret) = self.build_route(&id, config.route, old, &mut writes)?;
        let route_changed = old.is_some_and(|s| {
            s.account.route != route
                || s.proxy_secret.as_ref().map(|v| &v.secret_ref)
                    != proxy_secret.as_ref().map(|v| &v.secret_ref)
        });
        let route_revision = match old {
            Some(s) if route_changed => next_version(s.account.route_revision)?,
            Some(s) => s.account.route_revision,
            None => 1,
        };
        let source = old
            .filter(|s| same_mailbox_source(&s.account.connection, &config.connection))
            .map(|s| s.account.mailbox_source_id.clone())
            .unwrap_or_else(new_id);
        let now = now();
        let account = Account {
            id,
            revision: old
                .map(|s| next_version(s.account.revision))
                .transpose()?
                .unwrap_or(1),
            display_name: profile.display_name,
            color: profile.color,
            sender_name: profile.sender_name,
            use_provider_icon: profile.use_provider_icon,
            icon: old.and_then(|s| s.account.icon.clone()),
            sync_window: profile.sync_window,
            sync_interval: profile.sync_interval,
            offline_window: profile.offline_window,
            email_address: config.email_address,
            provider_id: config.provider_id,
            mailbox_source_id: source,
            authentication,
            connection: config.connection,
            default_route_revision: matches!(route, RouteConfig::Inherit)
                .then_some(self.default_route_revision()),
            route,
            route_revision,
            connection_status: ConnectionStatus::Unverified,
            created_at: old
                .map(|s| s.account.created_at.clone())
                .unwrap_or_else(|| now.clone()),
            updated_at: now,
        };
        Ok((
            Snapshot {
                account,
                profiles,
                proxy_secret,
                graph_base_url: None,
                local_folder_source_policy: LocalFolderSourcePolicy::default(),
                confirm_authoritative_destroy: false,
            },
            writes,
        ))
    }

    fn build_profile(
        &self,
        account_id: &str,
        old: Option<&AuthRecord>,
        update: SecretUpdate,
        endpoints: &[TrustEndpoint],
        copy: bool,
        writes: &mut Vec<(String, SecretValue)>,
    ) -> Result<AuthRecord, AppError> {
        match update {
            SecretUpdate::Keep => {
                let old = old.ok_or_else(|| AppError::validation("authentication"))?;
                if old.oauth.is_some() {
                    return Err(AppError::validation("authentication"));
                }
                let value = self
                    .secrets
                    .get(&old.secret_ref)?
                    .ok_or_else(|| AppError::new(ErrorCode::SecretMissing))?;
                if !copy {
                    return Ok(old.clone());
                }
                let mut profile = old.clone();
                profile.id = new_id();
                profile.secret_ref = secret_key(account_id);
                profile.generation = 1;
                writes.push((profile.secret_ref.clone(), value));
                Ok(profile)
            }
            SecretUpdate::Replace { value } => {
                validate_secret(&value, "authentication")?;
                let profile = AuthRecord {
                    id: old
                        .filter(|_| !copy)
                        .map(|p| p.id.clone())
                        .unwrap_or_else(new_id),
                    generation: old
                        .filter(|_| !copy)
                        .map(|p| next_version(p.generation))
                        .transpose()?
                        .unwrap_or(1),
                    secret_ref: secret_key(account_id),
                    trusted_endpoints: endpoints.to_vec(),
                    oauth: None,
                };
                writes.push((profile.secret_ref.clone(), value));
                Ok(profile)
            }
        }
    }

    fn build_route(
        &self,
        account_id: &str,
        input: RouteInput,
        old: Option<&Snapshot>,
        writes: &mut Vec<(String, SecretValue)>,
    ) -> Result<(RouteConfig, Option<ProxySecret>), AppError> {
        match input {
            RouteInput::Direct => Ok((RouteConfig::Direct, None)),
            RouteInput::Inherit => Ok((RouteConfig::Inherit, None)),
            RouteInput::Custom {
                proxy_kind,
                host,
                port,
                dns,
                image_proxy_dns,
                confirm_image_proxy_dns,
                authentication,
            } => {
                let same_image_proxy = old.is_some_and(|snapshot| {
                    matches!(&snapshot.account.route, RouteConfig::Custom {
                        proxy_kind: old_kind, host: old_host, port: old_port,
                        image_proxy_dns: true, authentication: old_auth, ..
                    } if *old_kind == proxy_kind && *old_host == host && *old_port == port
                        && old_auth.as_ref().map(|auth| &auth.username)
                            == authentication.as_ref().map(|auth| &auth.username))
                });
                // Forwarding an old boolean does not grant a changed proxy.
                let image_proxy_dns =
                    image_proxy_dns && (confirm_image_proxy_dns || same_image_proxy);
                let old_secret = old.and_then(|s| s.proxy_secret.as_ref());
                let mut proxy_secret = None;
                let authentication = if let Some(auth) = authentication {
                    let endpoint = proxy_endpoint(proxy_kind, &host, port, &auth.username);
                    let secret = match auth.password {
                        SecretUpdate::Keep => {
                            let secret = old_secret
                                .ok_or_else(|| AppError::validation("route.authentication"))?;
                            if self.secrets.get(&secret.secret_ref)?.is_none() {
                                return Err(AppError::new(ErrorCode::SecretMissing));
                            }
                            secret.clone()
                        }
                        SecretUpdate::Replace { value } => {
                            validate_secret(&value, "route.authentication.password")?;
                            let secret = ProxySecret {
                                secret_ref: secret_key(account_id),
                                generation: old_secret
                                    .map(|s| next_version(s.generation))
                                    .transpose()?
                                    .unwrap_or(1),
                                trusted_endpoint: endpoint.clone(),
                            };
                            writes.push((secret.secret_ref.clone(), value));
                            secret
                        }
                    };
                    let trust = if secret.trusted_endpoint == endpoint {
                        CredentialTrust::Trusted
                    } else {
                        CredentialTrust::NeedsConfirmation
                    };
                    proxy_secret = Some(secret);
                    Some(ProxyAuthenticationSummary {
                        username: auth.username,
                        password_configured: true,
                        trust,
                    })
                } else {
                    None
                };
                Ok((
                    RouteConfig::Custom {
                        proxy_kind,
                        host,
                        port,
                        dns,
                        image_proxy_dns,
                        authentication,
                    },
                    proxy_secret,
                ))
            }
        }
    }

    fn matches_secrets(
        &self,
        snapshot: &Snapshot,
        config: &ConnectionInput,
    ) -> Result<bool, AppError> {
        let mut comparisons = vec![];
        let AuthenticationInput::Password { credentials } = &config.authentication else {
            return Ok(false);
        };
        let receive = snapshot
            .profile(&snapshot.account.authentication.receive().id)
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
        match credentials {
            PasswordAuthenticationInput::Shared { password } => {
                comparisons.push((&receive.secret_ref, password))
            }
            PasswordAuthenticationInput::Separate {
                imap_password,
                smtp_password,
            } => {
                let smtp = snapshot
                    .profile(&snapshot.account.authentication.submit().id)
                    .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
                comparisons.push((&receive.secret_ref, imap_password));
                comparisons.push((&smtp.secret_ref, smtp_password));
            }
            PasswordAuthenticationInput::Pop3 {
                password,
                smtp_password,
            } => {
                comparisons.push((&receive.secret_ref, password));
                if let Some(update) = smtp_password {
                    let smtp = snapshot
                        .profile(&snapshot.account.authentication.submit().id)
                        .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
                    comparisons.push((&smtp.secret_ref, update));
                }
            }
        }
        if let RouteInput::Custom {
            authentication: Some(auth),
            ..
        } = &config.route
        {
            let secret = snapshot
                .proxy_secret
                .as_ref()
                .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
            comparisons.push((&secret.secret_ref, &auth.password));
        }
        for (key, update) in comparisons {
            let SecretUpdate::Replace { value } = update else {
                return Ok(false);
            };
            let saved = self
                .secrets
                .get(key)?
                .ok_or_else(|| AppError::new(ErrorCode::SecretMissing))?;
            if saved.expose_secret() != value.expose_secret() {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
fn new_id() -> String {
    Uuid::new_v4().to_string()
}
fn next_version(current: u32) -> Result<u32, AppError> {
    current
        .checked_add(1)
        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))
}
fn secret_key(account_id: &str) -> String {
    format!("mailx/{account_id}/{}", new_id())
}
fn same_mailbox_source(a: &MailConnection, b: &MailConnection) -> bool {
    match (a, b) {
        (MailConnection::ImapSmtp { imap: a, .. }, MailConnection::ImapSmtp { imap: b, .. }) => {
            same_source(a, b)
        }
        (MailConnection::Ews { ews: a, .. }, MailConnection::Ews { ews: b, .. }) => {
            a.url == b.url && a.username == b.username
        }
        (MailConnection::Pop3 { pop3: a, .. }, MailConnection::Pop3 { pop3: b, .. }) => {
            a.host == b.host && a.port == b.port && a.username == b.username
        }
        (MailConnection::Graph { .. }, MailConnection::Graph { .. }) => true,
        (MailConnection::Local { .. }, MailConnection::Local { .. }) => true,
        _ => false,
    }
}

fn same_source(a: &ConnectionConfig, b: &ConnectionConfig) -> bool {
    a.host == b.host && a.port == b.port && a.username == b.username
}
pub(crate) fn validate_uuid(value: &str, field: &str) -> Result<(), AppError> {
    Uuid::parse_str(value)
        .map(|_| ())
        .map_err(|_| AppError::validation(field))
}
/// A message id: a synced message's UUID or a local Sent copy's
/// `local-sent:<outbox id>` (sending.md section 9.2).
pub(crate) fn validate_email_id(value: &str) -> Result<(), AppError> {
    validate_uuid(
        value
            .strip_prefix(crate::mail::LOCAL_SENT_PREFIX)
            .unwrap_or(value),
        "emailId",
    )
}
/// Proxy sign-in limits, shared with the translation proxy settings.
pub(crate) const MAX_PROXY_USERNAME_BYTES: usize = 255;
pub(crate) const MAX_SECRET_BYTES: usize = 16384;

pub(crate) fn valid_text(value: &str, maximum: usize) -> bool {
    !value.trim().is_empty() && value.len() <= maximum && !value.chars().any(char::is_control)
}
fn validate_secret(value: &SecretValue, field: &str) -> Result<(), AppError> {
    let text = value.expose_secret();
    if text.trim().is_empty()
        || text.len() > MAX_SECRET_BYTES
        || text.chars().all(|c| c == '*' || c == '•')
        || text.contains('\0')
    {
        return Err(AppError::validation(field));
    }
    Ok(())
}
fn validate_host(host: &mut String, field: &str) -> Result<(), AppError> {
    *host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Ok(());
    }
    if host.is_empty()
        || host.len() > 253
        || !host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(AppError::validation(field));
    }
    Ok(())
}
fn validate_profile(profile: &mut AccountProfileInput) -> Result<(), AppError> {
    profile.display_name = profile.display_name.trim().to_owned();
    if !valid_text(&profile.display_name, 120) {
        return Err(AppError::validation("displayName"));
    }
    profile.color = match profile.color.take() {
        None => None,
        Some(value) => normalize_color(&value).ok_or_else(|| AppError::validation("color"))?,
    };
    profile.sender_name = match profile.sender_name.take() {
        None => None,
        Some(value) => {
            normalize_sender_name(&value).ok_or_else(|| AppError::validation("senderName"))?
        }
    };
    if profile.sync_window == Some(crate::settings::SyncWindow::Invalid) {
        return Err(AppError::validation("syncWindow"));
    }
    if profile.sync_interval == Some(crate::settings::SyncInterval::Invalid) {
        return Err(AppError::validation("syncInterval"));
    }
    if profile.offline_window == Some(crate::settings::OfflineWindow::Invalid) {
        return Err(AppError::validation("offlineWindow"));
    }
    Ok(())
}
/// Trimmed; an empty value clears the name. Control characters (CR and LF
/// included) are rejected because the name is written into the `From` header.
pub(super) fn normalize_sender_name(value: &str) -> Option<Option<String>> {
    let value = value.trim();
    if value.is_empty() {
        return Some(None);
    }
    (value.chars().count() <= 128 && !value.chars().any(char::is_control))
        .then(|| Some(value.to_owned()))
}
/// `#rrggbb` in lowercase; an empty value clears the color.
fn normalize_color(value: &str) -> Option<Option<String>> {
    let value = value.trim();
    if value.is_empty() {
        return Some(None);
    }
    let hex = value.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| Some(format!("#{}", hex.to_ascii_lowercase())))
}
/// Checks the proxy part of a route; shared by connection checks and sign-in,
/// which has a route but no mailbox address yet.
fn validate_route(route: &mut RouteInput) -> Result<(), AppError> {
    if let RouteInput::Custom {
        host,
        port,
        authentication,
        ..
    } = route
    {
        validate_host(host, "route.host")?;
        if *port == 0 {
            return Err(AppError::validation("route.port"));
        }
        if let Some(auth) = authentication {
            if !valid_text(&auth.username, MAX_PROXY_USERNAME_BYTES) {
                return Err(AppError::validation("route.authentication.username"));
            }
            if let SecretUpdate::Replace { value } = &auth.password {
                validate_secret(value, "route.authentication.password")?;
            }
        }
    }
    Ok(())
}

pub(crate) fn normalize_email_address(email: &str) -> Result<String, AppError> {
    let email = email.trim().to_owned();
    if !valid_text(&email, 320) || email.chars().any(char::is_whitespace) {
        return Err(AppError::validation("emailAddress"));
    }
    let (local, domain) = email
        .split_once('@')
        .ok_or_else(|| AppError::validation("emailAddress"))?;
    if local.is_empty() || domain.contains('@') {
        return Err(AppError::validation("emailAddress"));
    }
    let mut host = domain.to_owned();
    validate_host(&mut host, "emailAddress")?;
    Ok(email)
}

fn validate_mail_endpoint(
    connection: &mut ConnectionConfig,
    name: &str,
    default_username: &str,
) -> Result<(), AppError> {
    validate_host(&mut connection.host, &format!("{name}.host"))?;
    if connection.port == 0 {
        return Err(AppError::validation(&format!("{name}.port")));
    }
    // A trusted certificate means nothing without TLS, and only the
    // stored fingerprint form is accepted.
    if let Some(fingerprint) = &connection.trusted_certificate
        && (connection.tls == TlsMode::Plaintext
            || crate::net::CertificatePin::parse(fingerprint).is_none())
    {
        return Err(AppError::validation(&format!("{name}.trustedCertificate")));
    }
    // Match the frontend: Unicode White_Space plus the JavaScript BOM whitespace.
    connection.username = connection
        .username
        .trim_matches(|character: char| character.is_whitespace() || character == '\u{feff}')
        .to_owned();
    if connection.username.is_empty() {
        connection.username = default_username.to_owned();
    }
    if !valid_text(&connection.username, 320) {
        return Err(AppError::validation(&format!("{name}.username")));
    }
    Ok(())
}

fn validate_pop3_endpoint(
    connection: &mut Pop3Connection,
    default_username: &str,
) -> Result<(), AppError> {
    // The first-sync completion stamp is a record of a sync round, not a
    // setting: whatever a client sends is dropped, and the stored stamp is
    // what the account reports.
    connection.initial_sync_completed_at = None;
    validate_host(&mut connection.host, "pop3.host")?;
    if connection.port == 0 {
        return Err(AppError::validation("pop3.port"));
    }
    if let Some(fingerprint) = &connection.trusted_certificate
        && (connection.tls == TlsMode::Plaintext
            || crate::net::CertificatePin::parse(fingerprint).is_none())
    {
        return Err(AppError::validation("pop3.trustedCertificate"));
    }
    connection.username = connection
        .username
        .trim_matches(|character: char| character.is_whitespace() || character == '\u{feff}')
        .to_owned();
    if connection.username.is_empty() {
        connection.username = default_username.to_owned();
    }
    if !valid_text(&connection.username, 320) {
        return Err(AppError::validation("pop3.username"));
    }
    // The two fields describe one policy: days only exist for the policy that
    // measures them. The database enforces the same rule.
    match connection.leave_on_server {
        LeaveOnServerPolicy::DeleteAfterDays => match connection.leave_on_server_days {
            Some(days) if (1..=3650).contains(&days) => {}
            Some(_) => return Err(AppError::validation("pop3.leaveOnServerDays")),
            None => return Err(AppError::validation("pop3.leaveOnServerDays")),
        },
        _ => {
            if connection.leave_on_server_days.is_some() {
                return Err(AppError::validation("pop3.leaveOnServerDays"));
            }
        }
    }
    // "Keep everything on the server" and "delete there when I delete here"
    // contradict each other. Refuse the pair rather than save a switch the
    // account would never act on.
    if connection.leave_on_server == LeaveOnServerPolicy::KeepForever
        && connection.delete_on_server_when_deleted_locally
    {
        return Err(AppError::validation(
            "pop3.deleteOnServerWhenDeletedLocally",
        ));
    }
    Ok(())
}

fn validate_connection(config: &mut ConnectionInput) -> Result<(), AppError> {
    config.email_address = config.email_address.trim().to_owned();
    if !valid_text(&config.email_address, 320)
        || config.email_address.chars().any(char::is_whitespace)
    {
        return Err(AppError::validation("emailAddress"));
    }
    let parts: Vec<_> = config.email_address.split('@').collect();
    if parts.len() != 2 || parts[0].is_empty() {
        return Err(AppError::validation("emailAddress"));
    }
    let mut domain = parts[1].to_owned();
    validate_host(&mut domain, "emailAddress")?;
    if config.provider_id.as_ref().is_some_and(|id| {
        id.is_empty()
            || id.len() > 80
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }) {
        return Err(AppError::validation("providerId"));
    }
    if let MailConnection::ImapSmtp { imap, smtp } = &mut config.connection {
        for (name, connection) in [("imap", imap), ("smtp", smtp)] {
            validate_mail_endpoint(connection, name, &config.email_address)?;
        }
    }
    if let MailConnection::Pop3 { pop3, smtp, .. } = &mut config.connection {
        validate_pop3_endpoint(pop3, &config.email_address)?;
        if let Some(smtp) = smtp {
            validate_mail_endpoint(smtp, "smtp", &config.email_address)?;
        }
        // POP3 authenticates with a password only; there is no OAuth path yet.
        // The mode is its own shape: receive and, when present, send
        // credentials are separate profiles, never the IMAP shared/separate
        // shapes.
        if !matches!(
            config.authentication,
            AuthenticationInput::Password {
                credentials: PasswordAuthenticationInput::Pop3 { .. }
            }
        ) {
            return Err(AppError::validation("authentication"));
        }
    }
    // The reverse pairing: POP3 credentials on any other backend would build a
    // profile the connection type cannot store or use.
    if let AuthenticationInput::Password {
        credentials: PasswordAuthenticationInput::Pop3 { .. },
    } = &config.authentication
        && !matches!(config.connection, MailConnection::Pop3 { .. })
    {
        return Err(AppError::validation("authentication"));
    }
    // Reviewed OAuth providers are always encrypted with publicly trusted
    // certificates; their bearer never goes in the clear or to a pinned server.
    if let (AuthenticationInput::OAuth2 { .. }, MailConnection::ImapSmtp { imap, smtp }) =
        (&config.authentication, &config.connection)
    {
        for (name, connection) in [("imap", imap), ("smtp", smtp)] {
            if connection.tls == TlsMode::Plaintext {
                return Err(AppError::validation(&format!("{name}.tls")));
            }
            if connection.trusted_certificate.is_some() {
                return Err(AppError::validation(&format!("{name}.trustedCertificate")));
            }
        }
    }
    if let MailConnection::Ews { ews, .. } = &mut config.connection {
        ews.username = ews
            .username
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            .to_owned();
        if ews.username.is_empty() {
            ews.username = config.email_address.clone();
        }
        if !valid_text(&ews.username, 320) {
            return Err(AppError::validation("ews.username"));
        }
        if ews.url.trim().chars().any(char::is_control) {
            return Err(AppError::validation("ews.url"));
        }
        let url = url::Url::parse(ews.url.trim()).map_err(|_| AppError::validation("ews.url"))?;
        // `http` is the user's explicit choice of no encryption.
        if !matches!(url.scheme(), "https" | "http")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !valid_text(url.as_str(), 2048)
            || url.port() == Some(0)
        {
            return Err(AppError::validation("ews.url"));
        }
        let mut host = url.host_str().unwrap_or_default().to_owned();
        validate_host(&mut host, "ews.url")?;
        if let Some(fingerprint) = &ews.trusted_certificate
            && (url.scheme() != "https" || crate::net::CertificatePin::parse(fingerprint).is_none())
        {
            return Err(AppError::validation("ews.trustedCertificate"));
        }
        ews.url = url.to_string();
        if !matches!(
            config.authentication,
            AuthenticationInput::Password {
                credentials: PasswordAuthenticationInput::Shared { .. }
            }
        ) {
            return Err(AppError::validation("authentication"));
        }
    }
    if matches!(config.connection, MailConnection::Graph { .. })
        && !matches!(config.authentication, AuthenticationInput::OAuth2 { .. })
    {
        return Err(AppError::validation("authentication"));
    }
    validate_route(&mut config.route)?;
    if let AuthenticationInput::Password { credentials } = &config.authentication {
        for update in match credentials {
            PasswordAuthenticationInput::Shared { password } => vec![password],
            PasswordAuthenticationInput::Separate {
                imap_password,
                smtp_password,
            } => vec![imap_password, smtp_password],
            PasswordAuthenticationInput::Pop3 {
                password,
                smtp_password,
            } => {
                let mut updates = vec![password];
                updates.extend(smtp_password.as_ref());
                updates
            }
        } {
            if let SecretUpdate::Replace { value } = update {
                validate_secret(value, "authentication")?;
            }
        }
    }
    Ok(())
}

fn validate_create_secrets(config: &ConnectionInput) -> Result<(), AppError> {
    let AuthenticationInput::Password { credentials } = &config.authentication else {
        return Err(AppError::new(ErrorCode::Unsupported));
    };
    let any_keep = match credentials {
        PasswordAuthenticationInput::Shared { password } => matches!(password, SecretUpdate::Keep),
        PasswordAuthenticationInput::Separate {
            imap_password,
            smtp_password,
        } => {
            matches!(imap_password, SecretUpdate::Keep)
                || matches!(smtp_password, SecretUpdate::Keep)
        }
        PasswordAuthenticationInput::Pop3 {
            password,
            smtp_password,
        } => {
            matches!(password, SecretUpdate::Keep)
                || smtp_password
                    .as_ref()
                    .is_some_and(|update| matches!(update, SecretUpdate::Keep))
        }
    };
    if any_keep {
        return Err(AppError::validation("authentication"));
    }
    if matches!(
        &config.route,
        RouteInput::Custom {
            authentication: Some(ProxyAuthenticationInput {
                password: SecretUpdate::Keep,
                ..
            }),
            ..
        }
    ) {
        return Err(AppError::validation("route.authentication"));
    }
    Ok(())
}

/// No secret, password digest, or secret-derived value is included in this record.
fn canonical_config(
    profile: &AccountProfileInput,
    config: &ConnectionInput,
) -> Result<String, AppError> {
    let mode = match &config.authentication {
        AuthenticationInput::Password {
            credentials: PasswordAuthenticationInput::Shared { .. },
        } => "shared",
        AuthenticationInput::Password {
            credentials: PasswordAuthenticationInput::Separate { .. },
        } => "separate",
        AuthenticationInput::Password {
            credentials: PasswordAuthenticationInput::Pop3 { .. },
        } => "pop3",
        _ => return Err(AppError::new(ErrorCode::Unsupported)),
    };
    let route = match &config.route {
        RouteInput::Direct => serde_json::json!({"kind":"direct"}),
        RouteInput::Inherit => serde_json::json!({"kind":"inherit"}),
        RouteInput::Custom {
            proxy_kind,
            host,
            port,
            dns,
            image_proxy_dns,
            confirm_image_proxy_dns,
            authentication,
        } => {
            let mut route = serde_json::json!({"kind":"custom","proxyKind":proxy_kind,"host":host,"port":port,"dns":dns,"username":authentication.as_ref().map(|a|&a.username)});
            // Preserve create-request identities recorded before the policy existed.
            if *image_proxy_dns {
                route["imageProxyDns"] = serde_json::json!(true);
                route["confirmImageProxyDns"] = serde_json::json!(confirm_image_proxy_dns);
            }
            route
        }
    };
    let mut canonical = serde_json::json!({"displayName":profile.display_name,"emailAddress":config.email_address,"providerId":config.provider_id,"authenticationMode":mode,"route":route});
    if let serde_json::Value::Object(connection) =
        serde_json::to_value(&config.connection).map_err(|_| AppError::new(ErrorCode::Internal))?
    {
        canonical
            .as_object_mut()
            .expect("object")
            .extend(connection);
    }
    // Added only when set, so requests recorded before colors existed still match.
    if let Some(color) = &profile.color {
        canonical["color"] = serde_json::json!(color);
    }
    if let Some(sender_name) = &profile.sender_name {
        canonical["senderName"] = serde_json::json!(sender_name);
    }
    // The default stays absent so requests recorded before this preference match.
    if !profile.use_provider_icon {
        canonical["useProviderIcon"] = serde_json::json!(false);
    }
    if let Some(sync_window) = profile.sync_window {
        canonical["syncWindow"] = serde_json::json!(sync_window);
    }
    if let Some(sync_interval) = profile.sync_interval {
        canonical["syncInterval"] = serde_json::json!(sync_interval);
    }
    if let Some(offline_window) = profile.offline_window {
        canonical["offlineWindow"] = serde_json::json!(offline_window);
    }
    encode(&canonical)
}

/// Periodically reclaims retired, unreferenced MIME/attachment blobs in small
/// non-blocking batches so long-running desktop and self-hosted runtimes do not
/// wait for a process restart to free disk space.
pub(crate) fn spawn_retired_blob_pruner(
    service: &std::sync::Arc<std::sync::Mutex<AccountService>>,
    runtime: &tokio::runtime::Handle,
) -> tokio::task::AbortHandle {
    const INTERVAL: std::time::Duration = std::time::Duration::from_secs(600);
    const MIN_AGE_SECS: i64 = 300;
    const BATCH_LIMIT: usize = 100;
    let weak = std::sync::Arc::downgrade(service);
    let task = runtime.spawn(async move {
        loop {
            tokio::time::sleep(INTERVAL).await;
            let Some(service) = weak.upgrade() else {
                return;
            };
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(mut service) = service.try_lock() {
                    let _ = service.prune_retired_blobs(MIN_AGE_SECS, BATCH_LIMIT);
                }
            })
            .await;
        }
    });
    task.abort_handle()
}

#[cfg(test)]
mod oauth_e2e_tests;

#[cfg(test)]
mod lock_tests {
    use super::*;
    use crate::secrets::test_support::MemorySecrets;

    #[test]
    fn a_panic_while_holding_the_service_keeps_later_calls_working() {
        let directory = tempfile::TempDir::new().unwrap();
        let service = Arc::new(Mutex::new(
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap(),
        ));
        let held = service.clone();
        let crashed = std::thread::spawn(move || {
            let guard = held.lock().unwrap();
            guard
                .storage
                .db
                .execute_batch("BEGIN; CREATE TABLE interrupted_write (value INTEGER);")
                .unwrap();
            panic!("bug while holding the service");
        })
        .join();
        assert!(crashed.is_err());
        assert!(service.is_poisoned());

        let recovered = lock_service(&service);
        assert!(recovered.list().unwrap().is_empty());
        assert!(recovered.storage.db.is_autocommit());
        let leftover: i64 = recovered
            .storage
            .db
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'interrupted_write'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(leftover, 0);
        drop(recovered);
        assert!(!service.is_poisoned());
    }
}
