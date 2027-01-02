//! End-to-end encrypted configuration sync & `.mailxbak` backup engine.

pub mod backup;
pub mod collector;
pub mod crypto;
pub mod hlc;
pub mod merge;
pub mod model;
pub mod scheduler;
pub(crate) mod transport;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{SecondsFormat, Utc};
use tokio::runtime::Handle;
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::accounts::{AccountService, lock_service, types::SecretUpdate};
use crate::diagnostics::{DiagnosticEvent, E2eeDiagnosticBackend, E2eeSyncOperation};
use crate::error::{AppError, ErrorCode};
use crate::events::{CoreEvent, Events};
use crate::net::{CertificatePin, NetRoute};
use crate::secrets::{SecretStore, SecretValue};
use crate::settings::{ServiceRoute, SettingsStore};
use crate::storage::e2ee_sync::E2eeSyncRecordRow;
use crate::sync::cadence::Activity;

use self::backup::{
    export_backup_bytes, import_backup_bytes, preview_backup_bytes,
    write_local_safety_snapshot_with_vault_slots,
};
use self::collector::{
    ProfileTransfer, apply_remote_winners, collect_local_records, preview_remote_document,
};
use self::crypto::{
    DocumentEnvelopeMeta, FORMAT_NAME, KdfParams, SUPPORTED_FORMAT_VERSION, VaultDek, VaultUnlock,
    compute_document_mac, decode_recovery_key, decrypt_blob, encode_recovery_key, encrypt_blob,
    unwrap_dek_with_passphrase, wrap_dek_with_passphrase,
};
use self::hlc::{HlcTimestamp, now_utc_ms};
use self::merge::{finalize_document, is_stale_device, merge_records, validate_remote_document};
use self::model::{
    CURRENT_APP_VERSION, DEFAULT_REPO_SYNC_FILE_PATH, E2eeBackendConfigInput, E2eeBackendKind,
    E2eeBackendSummary, E2eeBackupImportOutcome, E2eeChangePassphraseRequest,
    E2eeConnectionTestInput, E2eeConnectionTestResult, E2eeDocumentSource, E2eeMergeStrategy,
    E2eeRecoveryKey, E2eeRecoveryKeyRequest, E2eeResetPassphraseRequest, E2eeSetupOrUnlockOutcome,
    E2eeSetupOrUnlockRequest, E2eeSyncChanged, E2eeSyncConfigInput, E2eeSyncPhase, E2eeSyncStatus,
    GIST_MAX_INLINE_BLOB_BYTES, GIST_MAX_TOTAL_INLINE_BYTES, InlineBlob, StoredBackendConfig,
    StoredRemoteMeta, StoredSyncConfig, SyncDocument, is_official_provider_url, record_kinds,
};
use self::scheduler::{CloudSyncScheduler, SchedulerTimings, SyncRunKind, SyncRunOutcome};
use self::transport::gist::{GistProvider, GistTransport, normalize_gist_id};
use self::transport::git_http::GitSmartHttpTransport;
use self::transport::gitea::GiteaTransport;
use self::transport::gitlab::GitLabTransport;
use self::transport::s3::S3Transport;
use self::transport::webdav::WebDavTransport;
use self::transport::{PutCondition, SyncTransport, SyncTransportError};

const BACKEND_CREDENTIAL_SECRET: &str = "mailx/e2ee-sync/backend-credential";
pub(crate) const SYNC_ROUTE_PROXY_PASSWORD_SECRET: &str = "mailx/e2ee-sync/proxy-password";
const MAX_CONFLICT_RETRIES: usize = 3;

fn dek_secret_key(vault_id: &str) -> String {
    format!("mailx/e2ee-sync/vault-dek/{vault_id}")
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse_remote_document(bytes: &[u8]) -> Result<SyncDocument, AppError> {
    let doc: SyncDocument =
        serde_json::from_slice(bytes).map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    if doc.format_version > SUPPORTED_FORMAT_VERSION {
        return Err(AppError::new(ErrorCode::SyncVaultIncompatible));
    }
    Ok(doc)
}

/// Picks how a `.mailxbak` archive is unlocked, and which passphrase protects the
/// pre-restore safety snapshot written before the import changes local data.
///
/// The snapshot reuses what the user typed, so the file they already hold opens
/// it too. A recovery phrase is normalised first: retyping it with different
/// spacing must not lock the user out of their own pre-restore copy.
fn backup_unlock<'a>(
    passphrase: Option<&'a SecretValue>,
    recovery_key: Option<&'a SecretValue>,
) -> Result<(VaultUnlock<'a>, String), AppError> {
    match (passphrase, recovery_key) {
        (Some(passphrase), None) => {
            let text = passphrase.expose_secret();
            Ok((VaultUnlock::Passphrase(text), text.to_owned()))
        }
        (None, Some(key)) => {
            let text = key.expose_secret();
            let dek = decode_recovery_key(text)
                .map_err(|_| AppError::new(ErrorCode::SyncRecoveryKeyInvalid))?;
            Ok((VaultUnlock::RecoveryKey(text), encode_recovery_key(&dek)))
        }
        _ => Err(AppError::validation("unlock")),
    }
}

#[derive(Default)]
struct RuntimeStatus {
    syncing: bool,
    debouncing: bool,
    last_error: Option<AppError>,
    last_rate_limit_retry_after: Option<Duration>,
    had_sync_failure: bool,
}

fn diag_backend(backend: &StoredBackendConfig) -> E2eeDiagnosticBackend {
    match backend {
        StoredBackendConfig::Webdav { .. } => E2eeDiagnosticBackend::Webdav,
        StoredBackendConfig::S3 { .. } => E2eeDiagnosticBackend::S3,
        StoredBackendConfig::GithubGist { .. } => E2eeDiagnosticBackend::GithubGist,
        StoredBackendConfig::Gitee { .. } => E2eeDiagnosticBackend::Gitee,
        StoredBackendConfig::Gitea { .. } => E2eeDiagnosticBackend::Gitea,
        StoredBackendConfig::Gitlab { .. } => E2eeDiagnosticBackend::Gitlab,
        StoredBackendConfig::Cnb { .. } => E2eeDiagnosticBackend::Cnb,
    }
}

/// The diagnostic metadata of a document that was just pushed after re-wrapping
/// its key slot, kept so the local row can record it once the push succeeded.
struct RepackedDocument {
    vault_id: String,
    app_version: Option<String>,
    updated_by_device: String,
    updated_at_ms: u64,
    key_slots: Vec<crypto::KeySlot>,
    can_advance_remote_watermark: bool,
}

struct SyncingGuard<'a>(&'a Mutex<RuntimeStatus>);

impl Drop for SyncingGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut rt) = self.0.lock() {
            rt.syncing = false;
        }
    }
}

pub(crate) type AccountsReconcileFn = Arc<dyn Fn(&[String], &[String]) + Send + Sync>;
pub(crate) type SettingsReconcileFn = Arc<dyn Fn() + Send + Sync>;
type SyncApplyResult = (u32, Option<u64>, Vec<String>, Vec<String>);

/// Optional host-provided resolver (desktop only) that fetches an in-memory
/// GitHub token for a hostname via the local `gh` CLI without storing it.
pub type GithubCliTokenResolver = Arc<dyn Fn(&str) -> Result<SecretValue, AppError> + Send + Sync>;

enum CredentialSource {
    Stored,
    Override(Option<SecretValue>),
}

fn github_cli_hostname(api_url: &str) -> String {
    let trimmed = api_url.trim();
    if trimmed.is_empty() {
        return "github.com".to_owned();
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return "github.com".to_owned();
    };
    let Some(host) = parsed.host_str() else {
        return "github.com".to_owned();
    };
    let lower = host.to_ascii_lowercase();
    if lower == "api.github.com" || lower == "github.com" || lower.ends_with(".github.com") {
        "github.com".to_owned()
    } else {
        lower
    }
}

pub struct CloudSyncManager {
    data_dir: PathBuf,
    service: std::sync::Weak<Mutex<AccountService>>,
    settings: Arc<RwLock<Arc<SettingsStore>>>,
    secrets: Arc<dyn SecretStore>,
    events: Events,
    sync_lock: tokio::sync::Mutex<()>,
    config_epoch: AtomicU64,
    runtime_status: Arc<Mutex<RuntimeStatus>>,
    scheduler: Mutex<Option<CloudSyncScheduler>>,
    on_accounts_reconcile: AccountsReconcileFn,
    on_settings_reconcile: SettingsReconcileFn,
    rethread_notify: Arc<tokio::sync::Notify>,
    gh_cli_resolver: RwLock<Option<GithubCliTokenResolver>>,
}

impl CloudSyncManager {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        data_dir: &Path,
        service: &Arc<Mutex<AccountService>>,
        settings: Arc<RwLock<Arc<SettingsStore>>>,
        secrets: Arc<dyn SecretStore>,
        events: Events,
        runtime: Handle,
        rethread_notify: Arc<tokio::sync::Notify>,
        on_accounts_reconcile: AccountsReconcileFn,
        on_settings_reconcile: SettingsReconcileFn,
    ) -> Arc<Self> {
        let manager = Arc::new(Self {
            data_dir: data_dir.to_owned(),
            service: Arc::downgrade(service),
            settings,
            secrets,
            events,
            sync_lock: tokio::sync::Mutex::new(()),
            config_epoch: AtomicU64::new(1),
            runtime_status: Arc::new(Mutex::new(RuntimeStatus::default())),
            scheduler: Mutex::new(None),
            on_accounts_reconcile,
            on_settings_reconcile,
            rethread_notify,
            gh_cli_resolver: RwLock::new(None),
        });

        let weak_run = Arc::downgrade(&manager);
        let runner = Arc::new(move |kind: SyncRunKind| {
            let weak = weak_run.clone();
            Box::pin(async move {
                let Some(mgr) = weak.upgrade() else {
                    return SyncRunOutcome::Skipped;
                };
                mgr.run_scheduled_sync(kind).await
            })
                as std::pin::Pin<Box<dyn std::future::Future<Output = SyncRunOutcome> + Send>>
        });

        let weak_db = Arc::downgrade(&manager);
        let on_debouncing = Arc::new(move |debouncing: bool| {
            let Some(mgr) = weak_db.upgrade() else {
                return;
            };
            if let Ok(mut rt) = mgr.runtime_status.lock() {
                rt.debouncing = debouncing;
            }
            if let Ok(status) = mgr.status() {
                mgr.emit_status(status, 0, None);
            }
        });

        let sched =
            CloudSyncScheduler::spawn(&runtime, SchedulerTimings::default(), runner, on_debouncing);
        if let Ok(mut slot) = manager.scheduler.lock() {
            *slot = Some(sched);
        }
        manager
    }

    pub fn set_github_cli_token_resolver(&self, resolver: GithubCliTokenResolver) {
        if let Ok(mut slot) = self.gh_cli_resolver.write() {
            *slot = Some(resolver);
        }
    }

    pub(crate) fn settings_store(&self) -> Arc<SettingsStore> {
        self.settings.read().expect("settings lock").clone()
    }

    fn upgrade_service(&self) -> Result<Arc<Mutex<AccountService>>, AppError> {
        self.service
            .upgrade()
            .ok_or_else(|| AppError::new(ErrorCode::StorageUnavailable))
    }

    fn map_transport_err(&self, err: SyncTransportError) -> AppError {
        if matches!(err, SyncTransportError::RateLimited { .. })
            && let Ok(mut rt) = self.runtime_status.lock()
        {
            rt.last_rate_limit_retry_after =
                Some(Duration::from_secs(err.retry_after_secs().unwrap_or(60)));
        }
        err.to_app_error()
    }

    fn emit_sync_diagnostic(&self, event: DiagnosticEvent) {
        if let Some(service) = self.service.upgrade() {
            let svc = lock_service(&service);
            svc.storage().emit_diagnostic(event);
        }
    }

    pub(crate) fn notify_local_dirty(&self, kind: &str, record_id: &str, deleted: bool) {
        let now_ms = now_utc_ms();
        let auto_sync_ready = {
            let Some(service) = self.service.upgrade() else {
                return;
            };
            let svc = lock_service(&service);
            let state = svc.storage().load_e2ee_sync_state().ok().flatten();
            let Some(st) = state else {
                return;
            };
            if st.config.backend.is_none() || !record_kinds::enabled_by(kind, &st.config.categories)
            {
                return;
            }
            let alias = |id: &str| -> String {
                st.config
                    .account_id_aliases
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| id.to_owned())
            };
            let effective_id: String = match kind {
                record_kinds::ACCOUNT
                | record_kinds::SECRET_ACCOUNT
                | record_kinds::ACCOUNT_OFFLINE => alias(record_id),
                record_kinds::SIGNATURE_BINDING
                | record_kinds::SIGNATURE_REPLY_BINDING
                | record_kinds::SENT_FOLDER_TARGET => {
                    if let Some(acct) = record_id.strip_prefix("account:") {
                        format!("account:{}", alias(acct))
                    } else {
                        record_id.to_owned()
                    }
                }
                record_kinds::FOLDER_ROLE_OVERRIDE => {
                    if let Some((acct, role)) = record_id.split_once(':') {
                        format!("{}:{role}", alias(acct))
                    } else {
                        record_id.to_owned()
                    }
                }
                record_kinds::TEMPLATE_BINDING => {
                    let parts: Vec<&str> = record_id.split(':').collect();
                    if parts.len() == 3 && parts[0] == "account" {
                        format!("account:{}:{}", alias(parts[1]), parts[2])
                    } else {
                        record_id.to_owned()
                    }
                }
                record_kinds::IDENTITY_DISMISSAL => {
                    let stripped = record_id.strip_prefix("raw:").unwrap_or(record_id);
                    if let Some((acct, addr)) = stripped.split_once(':') {
                        format!("raw:{}:{}", alias(acct), addr.to_ascii_lowercase())
                    } else {
                        format!("raw:{}", stripped.to_ascii_lowercase())
                    }
                }
                record_kinds::SENDER_RULE
                | record_kinds::CONTACT_SUPPRESSION
                | record_kinds::OPENPGP_SENDER_KEY => {
                    let stripped = record_id.strip_prefix("raw:").unwrap_or(record_id);
                    format!("raw:{}", stripped.to_ascii_lowercase())
                }
                record_kinds::CONTACT_AGGREGATION => {
                    let stripped = record_id.strip_prefix("raw:").unwrap_or(record_id);
                    if let Some((addr, sn_key)) = stripped.split_once('\n') {
                        format!("raw:{}\n{sn_key}", addr.to_ascii_lowercase())
                    } else {
                        format!("raw:{}\n", stripped.to_ascii_lowercase())
                    }
                }
                record_kinds::MESSAGE_TAG | record_kinds::FOLDER_PREF => {
                    let stripped = record_id.strip_prefix("raw:").unwrap_or(record_id);
                    if let Some((acct, rest)) = stripped.split_once('\n') {
                        format!("raw:{}\n{rest}", alias(acct))
                    } else {
                        format!("raw:{stripped}")
                    }
                }
                _ => record_id.to_owned(),
            };
            let _ = svc
                .storage()
                .mark_e2ee_record_dirty(kind, &effective_id, deleted, now_ms);
            // Clear any stale deferred pending envelope for this exact record key so
            // an explicit local edit (e.g. local sidebar tweak) takes precedence instead
            // of being overwritten on the next pending replay.
            let _ = svc
                .storage()
                .delete_e2ee_pending(&format!("{kind}:{effective_id}"));
            st.config.auto_sync && st.vault_id.is_some()
        };
        if auto_sync_ready
            && let Ok(guard) = self.scheduler.lock()
            && let Some(sched) = guard.as_ref()
        {
            sched.notify_dirty();
        }
    }

    pub(crate) fn set_activity(&self, activity: Activity) {
        if let Ok(guard) = self.scheduler.lock()
            && let Some(sched) = guard.as_ref()
        {
            sched.set_activity(activity);
        }
    }

    /// Replays any deferred `e2ee_sync_pending` records locally using an
    /// already-unlocked `dek` without touching the remote transport.
    fn replay_pending_with_dek(&self, dek: &VaultDek, vault_id: &str) -> Result<u32, AppError> {
        let settings = self.settings_store();
        let report = {
            let service = self.upgrade_service()?;
            let mut svc = lock_service(&service);
            let pending = svc.storage().list_e2ee_pending()?;
            if pending.is_empty() {
                return Ok(0);
            }
            let state_row = svc.storage().ensure_e2ee_sync_state()?;
            apply_remote_winners(
                &mut svc,
                &settings,
                &*self.secrets,
                dek,
                vault_id,
                &[],
                &BTreeMap::new(),
                &state_row.config.categories,
                &state_row.config.account_id_aliases,
                ProfileTransfer::Cloud(None),
                false,
            )?
        };
        if report.settings_revision.is_some() {
            (self.on_settings_reconcile)();
            self.rethread_notify.notify_one();
        }
        if !report.affected_account_ids.is_empty() || !report.offline_window_account_ids.is_empty()
        {
            (self.on_accounts_reconcile)(
                &report.affected_account_ids,
                &report.offline_window_account_ids,
            );
        }
        if (report.applied_records > 0 || report.settings_revision.is_some())
            && let Ok(st) = self.status()
        {
            self.emit_status(st, report.applied_records, report.settings_revision);
        }
        Ok(report.applied_records)
    }

    /// Replays deferred `e2ee_sync_pending` records immediately if the cloud
    /// sync vault is currently unlocked on this device (for example right after
    /// manually importing an OpenPGP private key while `secrets` sync is off).
    pub(crate) fn replay_pending_if_unlocked(&self) -> u32 {
        let vault_id = {
            let Some(service) = self.service.upgrade() else {
                return 0;
            };
            let svc = lock_service(&service);
            match svc.storage().load_e2ee_sync_state() {
                Ok(Some(st)) if st.config.backend.is_some() => st.vault_id,
                _ => None,
            }
        };
        let Some(vault_id) = vault_id else {
            return 0;
        };
        let Ok(dek) = self.load_cached_dek(&vault_id) else {
            return 0;
        };
        self.replay_pending_with_dek(&dek, &vault_id).unwrap_or(0)
    }

    pub async fn flush_on_exit(&self, budget: Duration) {
        let should_flush = {
            let Some(service) = self.service.upgrade() else {
                return;
            };
            let svc = lock_service(&service);
            let ready = svc
                .storage()
                .load_e2ee_sync_state()
                .ok()
                .flatten()
                .is_some_and(|st| {
                    st.config.backend.is_some() && st.config.auto_sync && st.vault_id.is_some()
                });
            ready && svc.storage().count_e2ee_dirty_records().unwrap_or(0) > 0
        };
        if should_flush {
            let _ = tokio::time::timeout(
                budget,
                self.run_sync_internal(
                    false,
                    E2eeMergeStrategy::Merge,
                    false,
                    E2eeSyncOperation::ScheduledSync,
                ),
            )
            .await;
        }
    }

    pub(crate) fn shutdown(&self) -> Vec<AbortHandle> {
        if let Ok(mut guard) = self.scheduler.lock()
            && let Some(sched) = guard.take()
        {
            return sched.shutdown();
        }
        Vec::new()
    }

    fn emit_status(
        &self,
        status: E2eeSyncStatus,
        applied_records: u32,
        settings_revision: Option<u64>,
    ) {
        self.events
            .emit(&CoreEvent::E2eeSync(Box::new(E2eeSyncChanged {
                status,
                applied_records,
                settings_revision,
            })));
    }

    fn build_route(
        &self,
        route: &ServiceRoute,
        password_override: Option<&SecretValue>,
    ) -> Result<NetRoute, AppError> {
        match route {
            ServiceRoute::Direct => Ok(NetRoute::default()),
            ServiceRoute::Proxy { .. } => {
                let proxy_pw = match password_override {
                    Some(p) => Some(p.clone()),
                    None => self.secrets.get(SYNC_ROUTE_PROXY_PASSWORD_SECRET)?,
                };
                Ok(route.net_route_with_default(
                    proxy_pw,
                    &crate::settings::DefaultNetworkRoute::Direct,
                    None,
                ))
            }
            ServiceRoute::Inherit => {
                let default_route = self
                    .settings
                    .read()
                    .ok()
                    .and_then(|s| s.get().ok())
                    .map(|snap| snap.settings.network.route)
                    .unwrap_or_default();
                let default_pw = if default_route.needs_password() {
                    self.secrets
                        .get(crate::settings::NETWORK_PROXY_PASSWORD_SECRET)?
                } else {
                    None
                };
                Ok(default_route.net_route(default_pw, false))
            }
        }
    }

    fn clone_net_route(route: &NetRoute) -> NetRoute {
        let mut cloned = route.clone();
        cloned.image_proxy_dns = false;
        cloned
    }

    async fn resolve_github_token(
        &self,
        api_url: &str,
        cred: Option<SecretValue>,
    ) -> Result<SecretValue, AppError> {
        if let Some(tok) = cred.filter(|t| !t.expose_secret().is_empty()) {
            return Ok(tok);
        }
        let resolver = self
            .gh_cli_resolver
            .read()
            .ok()
            .and_then(|g| g.clone())
            .ok_or_else(|| AppError::new(ErrorCode::SyncAuthFailed))?;
        let hostname = github_cli_hostname(api_url);
        tokio::task::spawn_blocking(move || resolver(&hostname))
            .await
            .map_err(|_| AppError::new(ErrorCode::SyncAuthFailed))?
    }

    async fn build_transport(
        &self,
        backend: &StoredBackendConfig,
        route: &NetRoute,
        cred_source: CredentialSource,
    ) -> Result<Box<dyn SyncTransport>, AppError> {
        let cred = match cred_source {
            CredentialSource::Stored => self.secrets.get(BACKEND_CREDENTIAL_SECRET)?,
            CredentialSource::Override(c) => c,
        };
        let pin = |raw: &Option<String>| raw.as_deref().and_then(CertificatePin::parse);
        match backend {
            StoredBackendConfig::Webdav {
                url,
                remote_path,
                username,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let t = WebDavTransport::new(
                    url,
                    remote_path,
                    username.clone(),
                    cred,
                    Self::clone_net_route(route),
                    *allow_insecure_http,
                    pin(trusted_certificate),
                )
                .map_err(|e| e.to_app_error())?;
                Ok(Box::new(t))
            }
            StoredBackendConfig::S3 {
                endpoint,
                region,
                bucket,
                prefix,
                access_key_id,
                path_style,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let secret_key = cred.ok_or_else(|| AppError::new(ErrorCode::SyncAuthFailed))?;
                let t = S3Transport::new(
                    endpoint,
                    region.clone(),
                    bucket.clone(),
                    prefix.clone(),
                    access_key_id.clone(),
                    secret_key,
                    *path_style,
                    Self::clone_net_route(route),
                    *allow_insecure_http,
                    pin(trusted_certificate),
                )
                .map_err(|e| e.to_app_error())?;
                Ok(Box::new(t))
            }
            StoredBackendConfig::GithubGist {
                gist_id,
                filename,
                api_url,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let token = self.resolve_github_token(api_url, cred).await?;
                let t = GistTransport::new(
                    GistProvider::GitHub,
                    api_url,
                    gist_id.clone(),
                    filename.clone(),
                    token,
                    Self::clone_net_route(route),
                    *allow_insecure_http,
                    pin(trusted_certificate),
                )
                .map_err(|e| e.to_app_error())?;
                Ok(Box::new(t))
            }
            StoredBackendConfig::Gitee {
                gist_id,
                filename,
                api_url,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let token = cred.ok_or_else(|| AppError::new(ErrorCode::SyncAuthFailed))?;
                let t = GistTransport::new(
                    GistProvider::Gitee,
                    api_url,
                    gist_id.clone(),
                    filename.clone(),
                    token,
                    Self::clone_net_route(route),
                    *allow_insecure_http,
                    pin(trusted_certificate),
                )
                .map_err(|e| e.to_app_error())?;
                Ok(Box::new(t))
            }
            StoredBackendConfig::Gitea {
                server_url,
                repo,
                file_path,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let token = cred.ok_or_else(|| AppError::new(ErrorCode::SyncAuthFailed))?;
                let t = GiteaTransport::new(
                    server_url,
                    repo,
                    file_path,
                    token,
                    Self::clone_net_route(route),
                    *allow_insecure_http,
                    pin(trusted_certificate),
                )
                .map_err(|e| e.to_app_error())?;
                Ok(Box::new(t))
            }
            StoredBackendConfig::Gitlab {
                server_url,
                repo,
                file_path,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let token = cred.ok_or_else(|| AppError::new(ErrorCode::SyncAuthFailed))?;
                let t = GitLabTransport::new(
                    server_url,
                    repo,
                    file_path,
                    token,
                    Self::clone_net_route(route),
                    *allow_insecure_http,
                    pin(trusted_certificate),
                )
                .map_err(|e| e.to_app_error())?;
                Ok(Box::new(t))
            }
            StoredBackendConfig::Cnb {
                server_url,
                repo,
                file_path,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let token = cred.ok_or_else(|| AppError::new(ErrorCode::SyncAuthFailed))?;
                let t = GitSmartHttpTransport::new_cnb(
                    server_url,
                    repo,
                    file_path,
                    token,
                    Self::clone_net_route(route),
                    *allow_insecure_http,
                    pin(trusted_certificate),
                )
                .map_err(|e| e.to_app_error())?;
                Ok(Box::new(t))
            }
        }
    }

    fn stored_backend_from_input<'a>(
        input: &'a E2eeBackendConfigInput,
        previous: Option<&StoredBackendConfig>,
    ) -> Result<(StoredBackendConfig, &'a SecretUpdate), AppError> {
        let validate_pin =
            |pin: &Option<String>, allow_insecure: bool| -> Result<Option<String>, AppError> {
                let Some(raw) = pin.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                    return Ok(None);
                };
                if allow_insecure {
                    return Err(AppError::validation("trustedCertificate"));
                }
                let lower = raw.to_ascii_lowercase();
                if CertificatePin::parse(&lower).is_none() {
                    return Err(AppError::validation("trustedCertificate"));
                }
                Ok(Some(lower))
            };

        let validate_managed_danger = |kind: E2eeBackendKind,
                                       raw_url: &str,
                                       allow_insecure: bool,
                                       pin: &Option<String>|
         -> Result<Option<String>, AppError> {
            let trimmed = raw_url.trim();
            if !trimmed.is_empty() && url::Url::parse(trimmed).is_err() {
                return Err(AppError::validation("url"));
            }
            let validated_pin = validate_pin(pin, allow_insecure)?;
            if is_official_provider_url(kind, trimmed)
                && (allow_insecure || validated_pin.is_some())
            {
                return Err(AppError::validation("backend"));
            }
            Ok(validated_pin)
        };

        let validate_repo = |raw: &str| -> Result<String, AppError> {
            let cleaned = raw.trim().trim_matches('/').trim_end_matches(".git");
            let segs: Vec<&str> = cleaned.split('/').map(str::trim).collect();
            if segs.len() < 2
                || segs.iter().any(|s| {
                    s.is_empty() || *s == "." || *s == ".." || s.chars().any(char::is_whitespace)
                })
            {
                return Err(AppError::validation("repo"));
            }
            Ok(segs.join("/"))
        };

        let normalize_repo_and_server = |kind: E2eeBackendKind,
                                         raw_server: &str,
                                         raw_repo: &str|
         -> Result<(String, String), AppError> {
            let mut server = raw_server.trim().trim_end_matches('/').to_owned();
            let repo_trimmed = raw_repo.trim();
            let repo_slug =
                if repo_trimmed.starts_with("http://") || repo_trimmed.starts_with("https://") {
                    let parsed =
                        url::Url::parse(repo_trimmed).map_err(|_| AppError::validation("repo"))?;
                    if server.is_empty()
                        && let Some(host) = parsed.host_str()
                    {
                        let origin = match parsed.port() {
                            Some(p) => format!("{}://{host}:{p}", parsed.scheme()),
                            None => format!("{}://{host}", parsed.scheme()),
                        };
                        if !is_official_provider_url(kind, &origin) {
                            server = origin;
                        }
                    }
                    let mut path = parsed.path().trim_matches('/').to_owned();
                    if let Some(idx) = path.find("/-/") {
                        path.truncate(idx);
                    } else if let Some(idx) = path.find("/src/") {
                        path.truncate(idx);
                    }
                    path
                } else {
                    repo_trimmed.to_owned()
                };

            match kind {
                E2eeBackendKind::Gitea => {
                    if let Some(stripped) = server.strip_suffix("/api/v1") {
                        server = stripped.trim_end_matches('/').to_owned();
                    }
                }
                E2eeBackendKind::Gitlab => {
                    if let Some(stripped) = server.strip_suffix("/api/v4") {
                        server = stripped.trim_end_matches('/').to_owned();
                    }
                }
                E2eeBackendKind::Cnb => {
                    if let Ok(parsed) = url::Url::parse(&server)
                        && let Some(host) = parsed.host_str()
                        && matches!(
                            host.to_ascii_lowercase().as_str(),
                            "api.cnb.cool" | "api.cnb.build"
                        )
                    {
                        server.clear();
                    }
                }
                _ => {}
            }

            let validated_repo = validate_repo(&repo_slug)?;
            Ok((server, validated_repo))
        };

        let normalize_repo_path = |raw: &str| -> Result<String, AppError> {
            let trimmed = raw.trim().trim_matches('/');
            if trimmed.is_empty() {
                return Ok(DEFAULT_REPO_SYNC_FILE_PATH.to_owned());
            }
            if trimmed.contains('\\') {
                return Err(AppError::validation("filePath"));
            }
            let segs: Vec<&str> = trimmed.split('/').map(str::trim).collect();
            if segs.iter().any(|s| {
                s.is_empty() || *s == "." || *s == ".." || s.chars().any(char::is_whitespace)
            }) {
                return Err(AppError::validation("filePath"));
            }
            Ok(segs.join("/"))
        };

        let (mut next, secret_update) = match input {
            E2eeBackendConfigInput::Webdav {
                url,
                remote_path,
                username,
                password,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let url = url.trim().to_owned();
                if url.is_empty() {
                    return Err(AppError::validation("url"));
                }
                let pin = validate_pin(trusted_certificate, *allow_insecure_http)?;
                (
                    StoredBackendConfig::Webdav {
                        url,
                        remote_path: remote_path.trim().to_owned(),
                        username: username.trim().to_owned(),
                        allow_insecure_http: *allow_insecure_http,
                        trusted_certificate: pin,
                    },
                    password,
                )
            }
            E2eeBackendConfigInput::S3 {
                endpoint,
                region,
                bucket,
                prefix,
                access_key_id,
                secret_access_key,
                path_style,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let endpoint = endpoint.trim().to_owned();
                let bucket = bucket.trim().to_owned();
                let access_key_id = access_key_id.trim().to_owned();
                if endpoint.is_empty() || bucket.is_empty() || access_key_id.is_empty() {
                    return Err(AppError::validation("s3"));
                }
                let pin = validate_pin(trusted_certificate, *allow_insecure_http)?;
                (
                    StoredBackendConfig::S3 {
                        endpoint,
                        region: region.trim().to_owned(),
                        bucket,
                        prefix: prefix.trim().to_owned(),
                        access_key_id,
                        path_style: *path_style,
                        allow_insecure_http: *allow_insecure_http,
                        trusted_certificate: pin,
                    },
                    secret_access_key,
                )
            }
            E2eeBackendConfigInput::GithubGist {
                gist_id,
                filename,
                api_url,
                token,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let api_url = api_url.trim().to_owned();
                let pin = validate_managed_danger(
                    E2eeBackendKind::GithubGist,
                    &api_url,
                    *allow_insecure_http,
                    trusted_certificate,
                )?;
                (
                    StoredBackendConfig::GithubGist {
                        gist_id: normalize_gist_id(gist_id),
                        filename: filename.trim().to_owned(),
                        api_url,
                        allow_insecure_http: *allow_insecure_http,
                        trusted_certificate: pin,
                    },
                    token,
                )
            }
            E2eeBackendConfigInput::Gitee {
                gist_id,
                filename,
                api_url,
                token,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let api_url = api_url.trim().to_owned();
                let pin = validate_managed_danger(
                    E2eeBackendKind::Gitee,
                    &api_url,
                    *allow_insecure_http,
                    trusted_certificate,
                )?;
                (
                    StoredBackendConfig::Gitee {
                        gist_id: normalize_gist_id(gist_id),
                        filename: filename.trim().to_owned(),
                        api_url,
                        allow_insecure_http: *allow_insecure_http,
                        trusted_certificate: pin,
                    },
                    token,
                )
            }
            E2eeBackendConfigInput::Gitea {
                server_url,
                repo,
                file_path,
                token,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let (server_url, repo) =
                    normalize_repo_and_server(E2eeBackendKind::Gitea, server_url, repo)?;
                let file_path = normalize_repo_path(file_path)?;
                let pin = validate_managed_danger(
                    E2eeBackendKind::Gitea,
                    &server_url,
                    *allow_insecure_http,
                    trusted_certificate,
                )?;
                (
                    StoredBackendConfig::Gitea {
                        server_url,
                        repo,
                        file_path,
                        allow_insecure_http: *allow_insecure_http,
                        trusted_certificate: pin,
                    },
                    token,
                )
            }
            E2eeBackendConfigInput::Gitlab {
                server_url,
                repo,
                file_path,
                token,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let (server_url, repo) =
                    normalize_repo_and_server(E2eeBackendKind::Gitlab, server_url, repo)?;
                let file_path = normalize_repo_path(file_path)?;
                let pin = validate_managed_danger(
                    E2eeBackendKind::Gitlab,
                    &server_url,
                    *allow_insecure_http,
                    trusted_certificate,
                )?;
                (
                    StoredBackendConfig::Gitlab {
                        server_url,
                        repo,
                        file_path,
                        allow_insecure_http: *allow_insecure_http,
                        trusted_certificate: pin,
                    },
                    token,
                )
            }
            E2eeBackendConfigInput::Cnb {
                server_url,
                repo,
                file_path,
                token,
                allow_insecure_http,
                trusted_certificate,
            } => {
                let (server_url, repo) =
                    normalize_repo_and_server(E2eeBackendKind::Cnb, server_url, repo)?;
                let file_path = normalize_repo_path(file_path)?;
                let pin = validate_managed_danger(
                    E2eeBackendKind::Cnb,
                    &server_url,
                    *allow_insecure_http,
                    trusted_certificate,
                )?;
                (
                    StoredBackendConfig::Cnb {
                        server_url,
                        repo,
                        file_path,
                        allow_insecure_http: *allow_insecure_http,
                        trusted_certificate: pin,
                    },
                    token,
                )
            }
        };

        // Security rule: if endpoint changed, never carry over a previous certificate pin silently.
        if let Some(prev) = previous
            && prev.endpoint_identity() != next.endpoint_identity()
        {
            let incoming_has_pin = match input {
                E2eeBackendConfigInput::Webdav {
                    trusted_certificate,
                    ..
                }
                | E2eeBackendConfigInput::S3 {
                    trusted_certificate,
                    ..
                }
                | E2eeBackendConfigInput::GithubGist {
                    trusted_certificate,
                    ..
                }
                | E2eeBackendConfigInput::Gitee {
                    trusted_certificate,
                    ..
                }
                | E2eeBackendConfigInput::Gitea {
                    trusted_certificate,
                    ..
                }
                | E2eeBackendConfigInput::Gitlab {
                    trusted_certificate,
                    ..
                }
                | E2eeBackendConfigInput::Cnb {
                    trusted_certificate,
                    ..
                } => trusted_certificate
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty()),
            };
            if !incoming_has_pin {
                match &mut next {
                    StoredBackendConfig::Webdav {
                        trusted_certificate,
                        ..
                    }
                    | StoredBackendConfig::S3 {
                        trusted_certificate,
                        ..
                    }
                    | StoredBackendConfig::GithubGist {
                        trusted_certificate,
                        ..
                    }
                    | StoredBackendConfig::Gitee {
                        trusted_certificate,
                        ..
                    }
                    | StoredBackendConfig::Gitea {
                        trusted_certificate,
                        ..
                    }
                    | StoredBackendConfig::Gitlab {
                        trusted_certificate,
                        ..
                    }
                    | StoredBackendConfig::Cnb {
                        trusted_certificate,
                        ..
                    } => {
                        *trusted_certificate = None;
                    }
                }
            }
        }

        Ok((next, secret_update))
    }

    fn summarize_backend(
        &self,
        backend: &StoredBackendConfig,
        cred_configured: bool,
    ) -> E2eeBackendSummary {
        match backend {
            StoredBackendConfig::Webdav {
                url,
                remote_path,
                username,
                allow_insecure_http,
                trusted_certificate,
            } => E2eeBackendSummary::Webdav {
                url: url.clone(),
                remote_path: remote_path.clone(),
                username: username.clone(),
                credential_configured: cred_configured,
                allow_insecure_http: *allow_insecure_http,
                trusted_certificate: trusted_certificate.clone(),
            },
            StoredBackendConfig::S3 {
                endpoint,
                region,
                bucket,
                prefix,
                access_key_id,
                path_style,
                allow_insecure_http,
                trusted_certificate,
            } => E2eeBackendSummary::S3 {
                endpoint: endpoint.clone(),
                region: region.clone(),
                bucket: bucket.clone(),
                prefix: prefix.clone(),
                access_key_id: access_key_id.clone(),
                credential_configured: cred_configured,
                path_style: *path_style,
                allow_insecure_http: *allow_insecure_http,
                trusted_certificate: trusted_certificate.clone(),
            },
            StoredBackendConfig::GithubGist {
                gist_id,
                filename,
                api_url,
                allow_insecure_http,
                trusted_certificate,
            } => E2eeBackendSummary::GithubGist {
                gist_id: gist_id.clone(),
                filename: filename.clone(),
                api_url: api_url.clone(),
                credential_configured: cred_configured,
                allow_insecure_http: *allow_insecure_http,
                trusted_certificate: trusted_certificate.clone(),
            },
            StoredBackendConfig::Gitee {
                gist_id,
                filename,
                api_url,
                allow_insecure_http,
                trusted_certificate,
            } => E2eeBackendSummary::Gitee {
                gist_id: gist_id.clone(),
                filename: filename.clone(),
                api_url: api_url.clone(),
                credential_configured: cred_configured,
                allow_insecure_http: *allow_insecure_http,
                trusted_certificate: trusted_certificate.clone(),
            },
            StoredBackendConfig::Gitea {
                server_url,
                repo,
                file_path,
                allow_insecure_http,
                trusted_certificate,
            } => E2eeBackendSummary::Gitea {
                server_url: server_url.clone(),
                repo: repo.clone(),
                file_path: file_path.clone(),
                credential_configured: cred_configured,
                allow_insecure_http: *allow_insecure_http,
                trusted_certificate: trusted_certificate.clone(),
            },
            StoredBackendConfig::Gitlab {
                server_url,
                repo,
                file_path,
                allow_insecure_http,
                trusted_certificate,
            } => E2eeBackendSummary::Gitlab {
                server_url: server_url.clone(),
                repo: repo.clone(),
                file_path: file_path.clone(),
                credential_configured: cred_configured,
                allow_insecure_http: *allow_insecure_http,
                trusted_certificate: trusted_certificate.clone(),
            },
            StoredBackendConfig::Cnb {
                server_url,
                repo,
                file_path,
                allow_insecure_http,
                trusted_certificate,
            } => E2eeBackendSummary::Cnb {
                server_url: server_url.clone(),
                repo: repo.clone(),
                file_path: file_path.clone(),
                credential_configured: cred_configured,
                allow_insecure_http: *allow_insecure_http,
                trusted_certificate: trusted_certificate.clone(),
            },
        }
    }

    pub fn status(&self) -> Result<E2eeSyncStatus, AppError> {
        let (state_row, pending_changes, needing_oauth, needing_oauth_ids, needing_security) = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            let st = svc.storage().load_e2ee_sync_state()?;
            let dirty = if st.is_some() {
                svc.storage().count_e2ee_dirty_records()?
            } else {
                0
            };
            let (oauth, oauth_ids, sec) = svc
                .storage()
                .account_attention_lists(&*self.secrets, true)?;
            (st, dirty, oauth, oauth_ids, sec)
        };
        let Some(state_row) = state_row else {
            return Ok(E2eeSyncStatus {
                phase: E2eeSyncPhase::Unconfigured,
                auto_sync: false,
                categories: model::E2eeSyncCategories::default(),
                backend: None,
                route: ServiceRoute::Inherit,
                route_password_configured: false,
                device_id: None,
                vault_id: None,
                remote_app_version: None,
                remote_updated_by_device: None,
                remote_updated_at_ms: None,
                pending_changes: 0,
                last_sync_at: None,
                last_error: None,
                accounts_needing_oauth: needing_oauth,
                accounts_needing_oauth_ids: needing_oauth_ids,
                accounts_needing_security_confirmation: needing_security,
                skipped_attachments_count: 0,
            });
        };
        let cred_configured = self.secrets.get(BACKEND_CREDENTIAL_SECRET)?.is_some();
        let route_pw_configured = self
            .secrets
            .get(SYNC_ROUTE_PROXY_PASSWORD_SECRET)?
            .is_some();
        let unlocked = state_row
            .vault_id
            .as_deref()
            .and_then(|vid| self.secrets.get(&dek_secret_key(vid)).ok().flatten())
            .is_some();

        let (syncing, debouncing, last_error) = self
            .runtime_status
            .lock()
            .map(|rt| (rt.syncing, rt.debouncing, rt.last_error.clone()))
            .unwrap_or((false, false, None));

        let phase = if state_row.config.backend.is_none() {
            E2eeSyncPhase::Unconfigured
        } else if !unlocked {
            E2eeSyncPhase::Locked
        } else if syncing {
            E2eeSyncPhase::Syncing
        } else if last_error.is_some() {
            E2eeSyncPhase::Error
        } else if debouncing {
            E2eeSyncPhase::Debouncing
        } else {
            E2eeSyncPhase::Idle
        };

        let backend_summary = state_row
            .config
            .backend
            .as_ref()
            .map(|b| self.summarize_backend(b, cred_configured));

        let last_remote_meta = state_row.config.last_remote_meta;
        Ok(E2eeSyncStatus {
            phase,
            auto_sync: state_row.config.auto_sync,
            categories: state_row.config.categories,
            backend: backend_summary,
            route: state_row.config.route,
            route_password_configured: route_pw_configured,
            device_id: Some(state_row.device_id),
            vault_id: state_row.vault_id,
            remote_app_version: last_remote_meta
                .as_ref()
                .and_then(|m| m.app_version.clone()),
            remote_updated_by_device: last_remote_meta
                .as_ref()
                .and_then(|m| m.updated_by_device.clone()),
            remote_updated_at_ms: last_remote_meta.as_ref().and_then(|m| m.updated_at_ms),
            pending_changes,
            last_sync_at: state_row.last_sync_at,
            last_error,
            accounts_needing_oauth: needing_oauth,
            accounts_needing_oauth_ids: needing_oauth_ids,
            accounts_needing_security_confirmation: needing_security,
            skipped_attachments_count: state_row.skipped_attachments_count,
        })
    }

    fn route_credential_scope(route: &ServiceRoute) -> Option<String> {
        match route {
            ServiceRoute::Inherit | ServiceRoute::Direct => None,
            ServiceRoute::Proxy {
                proxy_kind,
                host,
                port,
                username,
            } => {
                let user = username.trim();
                if user.is_empty() {
                    None
                } else {
                    Some(format!(
                        "{:?}:{}:{}:{}",
                        proxy_kind,
                        host.trim().to_ascii_lowercase(),
                        port,
                        user
                    ))
                }
            }
        }
    }

    pub fn save_config(&self, input: E2eeSyncConfigInput) -> Result<E2eeSyncStatus, AppError> {
        input.route.validate("e2eeSync.route")?;
        let previous = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            svc.storage().ensure_e2ee_sync_state()?
        };

        let (next_backend, secret_update) = match &input.backend {
            Some(b) => {
                let (sb, su) =
                    Self::stored_backend_from_input(b, previous.config.backend.as_ref())?;
                (Some(sb), Some(su))
            }
            None => (None, None),
        };

        let same_cred_scope = previous
            .config
            .backend
            .as_ref()
            .map(|b| b.credential_scope_identity())
            == next_backend.as_ref().map(|b| b.credential_scope_identity());

        if let Some(su) = secret_update {
            match su {
                SecretUpdate::Keep => {
                    if !same_cred_scope {
                        // Never reuse a previous provider/host/user credential across scopes.
                        let _ = self.secrets.delete(BACKEND_CREDENTIAL_SECRET);
                    }
                }
                SecretUpdate::Replace { value } => {
                    if value.expose_secret().is_empty() {
                        self.secrets.delete(BACKEND_CREDENTIAL_SECRET)?;
                    } else {
                        self.secrets.set(BACKEND_CREDENTIAL_SECRET, value)?;
                    }
                }
            }
        } else if previous.config.backend.is_some() {
            let _ = self.secrets.delete(BACKEND_CREDENTIAL_SECRET);
        }

        let next_route_scope = Self::route_credential_scope(&input.route);
        let same_route_scope =
            Self::route_credential_scope(&previous.config.route) == next_route_scope;
        match &input.route_password {
            SecretUpdate::Keep => {
                if !same_route_scope || next_route_scope.is_none() {
                    let _ = self.secrets.delete(SYNC_ROUTE_PROXY_PASSWORD_SECRET);
                }
            }
            SecretUpdate::Replace { value } => {
                if value.expose_secret().is_empty() {
                    self.secrets.delete(SYNC_ROUTE_PROXY_PASSWORD_SECRET)?;
                } else {
                    self.secrets.set(SYNC_ROUTE_PROXY_PASSWORD_SECRET, value)?;
                }
            }
        }

        let location_changed = previous
            .config
            .backend
            .as_ref()
            .map(|b| b.vault_location_identity())
            != next_backend.as_ref().map(|b| b.vault_location_identity());

        self.config_epoch.fetch_add(1, Ordering::SeqCst);

        {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            let mut row = svc.storage().ensure_e2ee_sync_state()?;
            row.config = StoredSyncConfig {
                backend: next_backend,
                categories: input.categories,
                auto_sync: input.auto_sync,
                route: input.route,
                last_remote_meta: if location_changed {
                    None
                } else {
                    previous.config.last_remote_meta.clone()
                },
                account_id_aliases: if location_changed {
                    BTreeMap::new()
                } else {
                    row.config.account_id_aliases.clone()
                },
                profiles_projection: if location_changed {
                    None
                } else {
                    row.config.profiles_projection.clone()
                },
                account_groups_projection: if location_changed {
                    None
                } else {
                    row.config.account_groups_projection.clone()
                },
                pref_opaque_fields: if location_changed {
                    BTreeMap::new()
                } else {
                    row.config.pref_opaque_fields.clone()
                },
                ai_opaque: if location_changed {
                    None
                } else {
                    row.config.ai_opaque.clone()
                },
                pending_rebound_accounts: if location_changed {
                    std::collections::BTreeSet::new()
                } else {
                    row.config.pending_rebound_accounts.clone()
                },
            };
            if location_changed {
                if let Some(old_vid) = row.vault_id.take() {
                    let _ = self.secrets.delete(&dek_secret_key(&old_vid));
                }
                row.last_remote_etag = None;
                row.last_remote_updated_at = None;
                row.last_synced_hlc = None;
                row.last_sync_at = None;
                row.skipped_attachments_count = 0;
                svc.storage().reset_e2ee_vault_tracking()?;
            } else {
                let newly_enabled_offline_cache = !previous.config.categories.offline_cache
                    && row.config.categories.offline_cache;
                let category_newly_enabled = (!previous.config.categories.accounts
                    && row.config.categories.accounts)
                    || (!previous.config.categories.contacts && row.config.categories.contacts)
                    || (!previous.config.categories.secrets && row.config.categories.secrets)
                    || (!previous.config.categories.compose_assets
                        && row.config.categories.compose_assets)
                    || (!previous.config.categories.organize && row.config.categories.organize)
                    || (!previous.config.categories.preferences
                        && row.config.categories.preferences)
                    || (!previous.config.categories.openpgp && row.config.categories.openpgp)
                    || (!previous.config.categories.network_routes
                        && row.config.categories.network_routes)
                    || newly_enabled_offline_cache;
                if category_newly_enabled {
                    // Force the next sync to fetch the remote vault document so
                    // newly enabled categories pull existing remote records immediately.
                    row.last_remote_etag = None;
                    row.last_remote_updated_at = None;
                }
                if newly_enabled_offline_cache {
                    // Treat any unsynced offline-cache values changed while disabled
                    // as untracked so enabling the category pulls existing remote
                    // settings instead of clobbering the vault.
                    svc.storage().clear_e2ee_offline_cache_tracking()?;
                }
                if !previous.config.categories.secrets && row.config.categories.secrets {
                    // Re-enabling secrets sync (e.g. after `clear_remote_secrets`) should
                    // allow locally held OpenPGP private keys to upload again instead of
                    // staying permanently suppressed by prior non-dirty tombstones.
                    let local_secret_fps: std::collections::HashSet<String> = svc
                        .storage()
                        .export_synced_openpgp_keys()?
                        .into_iter()
                        .filter_map(|(fp, _, sec)| sec.map(|_| fp))
                        .collect();
                    for rec in svc.storage().list_e2ee_sync_records()? {
                        if rec.kind == record_kinds::SECRET_OPENPGP
                            && rec.deleted
                            && !rec.dirty
                            && local_secret_fps.contains(&rec.record_id)
                        {
                            svc.storage().delete_e2ee_sync_record(&rec.record_key)?;
                        }
                    }
                }
                svc.storage()
                    .clear_disabled_e2ee_dirty_records(&row.config.categories)?;
            }
            svc.storage().save_e2ee_sync_state(&row)?;
        }

        if let Ok(mut rt) = self.runtime_status.lock() {
            rt.last_error = None;
            rt.last_rate_limit_retry_after = None;
            rt.had_sync_failure = false;
        }
        if let Ok(guard) = self.scheduler.lock()
            && let Some(sched) = guard.as_ref()
        {
            sched.reset_backoff();
        }
        let status = self.status()?;
        self.emit_status(status.clone(), 0, None);
        Ok(status)
    }

    pub async fn test_connection(
        &self,
        input: E2eeConnectionTestInput,
    ) -> Result<E2eeConnectionTestResult, AppError> {
        let started = Instant::now();
        input.route.validate("e2eeSync.route")?;
        let previous = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            svc.storage().ensure_e2ee_sync_state()?
        };
        let (backend, secret_update) =
            Self::stored_backend_from_input(&input.backend, previous.config.backend.as_ref())?;
        let backend_diag = diag_backend(&backend);

        let same_cred_scope = previous
            .config
            .backend
            .as_ref()
            .map(|b| b.credential_scope_identity())
            == Some(backend.credential_scope_identity());
        let cred_override = match secret_update {
            SecretUpdate::Replace { value } => {
                if value.expose_secret().is_empty() {
                    None
                } else {
                    Some(value.clone())
                }
            }
            SecretUpdate::Keep if same_cred_scope => self.secrets.get(BACKEND_CREDENTIAL_SECRET)?,
            SecretUpdate::Keep => None,
        };
        let next_route_scope = Self::route_credential_scope(&input.route);
        let same_route_scope = next_route_scope.is_some()
            && Self::route_credential_scope(&previous.config.route) == next_route_scope;
        let route_pw_override = match &input.route_password {
            SecretUpdate::Replace { value } => {
                if value.expose_secret().is_empty() {
                    None
                } else {
                    Some(value.clone())
                }
            }
            SecretUpdate::Keep if same_route_scope => {
                self.secrets.get(SYNC_ROUTE_PROXY_PASSWORD_SECRET)?
            }
            SecretUpdate::Keep => None,
        };
        let route = match &input.route {
            ServiceRoute::Inherit => self.build_route(&input.route, None)?,
            ServiceRoute::Direct => NetRoute::default(),
            ServiceRoute::Proxy { .. } => input.route.net_route_with_default(
                route_pw_override,
                &crate::settings::DefaultNetworkRoute::Direct,
                None,
            ),
        };

        let transport = match self
            .build_transport(&backend, &route, CredentialSource::Override(cred_override))
            .await
        {
            Ok(t) => t,
            Err(err) => {
                self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                    backend: Some(backend_diag),
                    operation: E2eeSyncOperation::TestConnection,
                    code: err.code,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
                return Ok(E2eeConnectionTestResult {
                    reachable: false,
                    remote_vault_exists: false,
                    remote_vault_id: None,
                    remote_format_version: None,
                    remote_app_version: None,
                    remote_updated_at_ms: None,
                    remote_incompatible_format: false,
                    certificate_rejected: None,
                    error: Some(err),
                });
            }
        };

        // Verify credentials, write permissions, target bucket/repo/snippet, and
        // required parent folders before probing vault contents.
        if let Err(err) = transport.test_access().await {
            let res = match err {
                SyncTransportError::Certificate(details) => E2eeConnectionTestResult {
                    reachable: false,
                    remote_vault_exists: false,
                    remote_vault_id: None,
                    remote_format_version: None,
                    remote_app_version: None,
                    remote_updated_at_ms: None,
                    remote_incompatible_format: false,
                    certificate_rejected: Some(*details),
                    error: Some(AppError::new(ErrorCode::SyncCertificate)),
                },
                other => E2eeConnectionTestResult {
                    reachable: false,
                    remote_vault_exists: false,
                    remote_vault_id: None,
                    remote_format_version: None,
                    remote_app_version: None,
                    remote_updated_at_ms: None,
                    remote_incompatible_format: false,
                    certificate_rejected: None,
                    error: Some(other.to_app_error()),
                },
            };
            if let Some(ref app_err) = res.error {
                self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                    backend: Some(backend_diag),
                    operation: E2eeSyncOperation::TestConnection,
                    code: app_err.code,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
            }
            return Ok(res);
        }

        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SyncDocumentHeaderProbe {
            format: String,
            format_version: u16,
            vault_id: String,
            #[serde(default)]
            app_version: Option<String>,
            #[serde(default)]
            updated_at_ms: Option<u64>,
        }

        let fetched = transport.fetch_document().await;
        match fetched {
            Ok(Some(doc_bytes)) => {
                let parsed = serde_json::from_slice::<SyncDocumentHeaderProbe>(&doc_bytes.bytes)
                    .ok()
                    .filter(|p| p.format == FORMAT_NAME);
                match parsed {
                    Some(probe) => Ok(E2eeConnectionTestResult {
                        reachable: true,
                        remote_vault_exists: true,
                        remote_vault_id: Some(probe.vault_id),
                        remote_format_version: Some(probe.format_version),
                        remote_app_version: probe.app_version,
                        remote_updated_at_ms: probe.updated_at_ms,
                        remote_incompatible_format: probe.format_version > SUPPORTED_FORMAT_VERSION,
                        certificate_rejected: None,
                        error: None,
                    }),
                    None => Ok(E2eeConnectionTestResult {
                        reachable: true,
                        remote_vault_exists: false,
                        remote_vault_id: None,
                        remote_format_version: None,
                        remote_app_version: None,
                        remote_updated_at_ms: None,
                        remote_incompatible_format: false,
                        certificate_rejected: None,
                        error: None,
                    }),
                }
            }
            Ok(None) => Ok(E2eeConnectionTestResult {
                reachable: true,
                remote_vault_exists: false,
                remote_vault_id: None,
                remote_format_version: None,
                remote_app_version: None,
                remote_updated_at_ms: None,
                remote_incompatible_format: false,
                certificate_rejected: None,
                error: None,
            }),
            Err(SyncTransportError::Certificate(details)) => {
                let err = AppError::new(ErrorCode::SyncCertificate);
                self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                    backend: Some(backend_diag),
                    operation: E2eeSyncOperation::TestConnection,
                    code: err.code,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
                Ok(E2eeConnectionTestResult {
                    reachable: false,
                    remote_vault_exists: false,
                    remote_vault_id: None,
                    remote_format_version: None,
                    remote_app_version: None,
                    remote_updated_at_ms: None,
                    remote_incompatible_format: false,
                    certificate_rejected: Some(*details),
                    error: Some(err),
                })
            }
            Err(other) => {
                let err = other.to_app_error();
                self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                    backend: Some(backend_diag),
                    operation: E2eeSyncOperation::TestConnection,
                    code: err.code,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
                Ok(E2eeConnectionTestResult {
                    reachable: false,
                    remote_vault_exists: false,
                    remote_vault_id: None,
                    remote_format_version: None,
                    remote_app_version: None,
                    remote_updated_at_ms: None,
                    remote_incompatible_format: false,
                    certificate_rejected: None,
                    error: Some(err),
                })
            }
        }
    }

    pub async fn setup_or_unlock(
        &self,
        req: E2eeSetupOrUnlockRequest,
    ) -> Result<E2eeSetupOrUnlockOutcome, AppError> {
        let started = Instant::now();
        let passphrase = req.passphrase.expose_secret();
        if passphrase.is_empty() {
            return Err(AppError::validation("passphrase"));
        }
        let recovery_key = match req.recovery_key.as_ref() {
            Some(raw) => {
                let trimmed = raw.expose_secret().trim();
                if trimmed.is_empty() {
                    return Err(AppError::new(ErrorCode::SyncRecoveryKeyInvalid));
                }
                Some(trimmed)
            }
            None => None,
        };

        let _guard = self.sync_lock.lock().await;
        let state_row = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            svc.storage().ensure_e2ee_sync_state()?
        };
        let backend = state_row
            .config
            .backend
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::SyncNotConfigured))?;
        let backend_diag = diag_backend(&backend);
        let route = self.build_route(&state_row.config.route, None)?;
        let transport = match self
            .build_transport(&backend, &route, CredentialSource::Stored)
            .await
        {
            Ok(t) => t,
            Err(err) => {
                self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                    backend: Some(backend_diag),
                    operation: E2eeSyncOperation::SetupOrUnlock,
                    code: err.code,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
                return Err(err);
            }
        };

        let remote_opt = match transport
            .fetch_document()
            .await
            .map_err(|e| self.map_transport_err(e))
        {
            Ok(opt) => opt,
            Err(err) => {
                self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                    backend: Some(backend_diag),
                    operation: E2eeSyncOperation::SetupOrUnlock,
                    code: err.code,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
                return Err(err);
            }
        };

        match remote_opt {
            None => {
                if recovery_key.is_some() {
                    let err = AppError::new(ErrorCode::NotFound);
                    self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                        backend: Some(backend_diag),
                        operation: E2eeSyncOperation::SetupOrUnlock,
                        code: err.code,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    });
                    return Err(err);
                }
                // Remote is empty: initialize a brand-new Vault DEK, wrap it, push while
                // holding `sync_lock`, and only persist `vault_id` + DEK once the remote
                // document (with its passphrase key_slot) is safely stored.
                let vault_id = Uuid::new_v4().to_string();
                let dek = VaultDek::generate().map_err(|_| AppError::new(ErrorCode::Internal))?;
                let kdf = KdfParams::generate_default()
                    .map_err(|_| AppError::new(ErrorCode::Internal))?;
                let slot = wrap_dek_with_passphrase(
                    &vault_id,
                    SUPPORTED_FORMAT_VERSION,
                    "slot_primary",
                    passphrase,
                    &dek,
                    kdf,
                )
                .map_err(|_| AppError::new(ErrorCode::Internal))?;

                if let Some(old_vid) = state_row.vault_id.as_deref() {
                    let _ = self.secrets.delete(&dek_secret_key(old_vid));
                    let service = self.upgrade_service()?;
                    let svc = lock_service(&service);
                    svc.storage().reset_e2ee_vault_tracking()?;
                }

                if let Err(err) =
                    Box::pin(self.push_initial_vault_locked(&dek, &vault_id, vec![slot])).await
                {
                    self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                        backend: Some(backend_diag),
                        operation: E2eeSyncOperation::SetupOrUnlock,
                        code: err.code,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    });
                    return Err(err);
                }

                self.secrets.set(
                    &dek_secret_key(&vault_id),
                    &SecretValue::new(dek.to_secret_string().to_string()),
                )?;
                {
                    let service = self.upgrade_service()?;
                    let svc = lock_service(&service);
                    let mut row = svc.storage().ensure_e2ee_sync_state()?;
                    row.vault_id = Some(vault_id);
                    svc.storage().save_e2ee_sync_state(&row)?;
                }

                let status = self.status()?;
                self.emit_status(status.clone(), 0, None);
                let words = encode_recovery_key(&dek)
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect();
                Ok(E2eeSetupOrUnlockOutcome::Ready {
                    status: Box::new(status),
                    created_new_vault: true,
                    recovery_key: Some(E2eeRecoveryKey { words }),
                })
            }
            Some(remote_raw) => {
                let doc = match parse_remote_document(&remote_raw.bytes) {
                    Ok(doc) => doc,
                    Err(err) => {
                        self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                            backend: Some(backend_diag),
                            operation: E2eeSyncOperation::SetupOrUnlock,
                            code: err.code,
                            elapsed_ms: started.elapsed().as_millis() as u64,
                        });
                        return Err(err);
                    }
                };
                let dek = if let Some(phrase) = recovery_key {
                    match decode_recovery_key(phrase)
                        .map_err(|_| AppError::new(ErrorCode::SyncRecoveryKeyInvalid))
                        .and_then(|dek| {
                            validate_remote_document(&doc, &dek)
                                .map_err(|_| AppError::new(ErrorCode::SyncRecoveryKeyInvalid))?;
                            Ok(dek)
                        }) {
                        Ok(dek) => dek,
                        Err(err) => {
                            self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                                backend: Some(backend_diag),
                                operation: E2eeSyncOperation::SetupOrUnlock,
                                code: err.code,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                            });
                            return Err(err);
                        }
                    }
                } else {
                    match unwrap_dek_with_passphrase(
                        &doc.vault_id,
                        doc.format_version,
                        &doc.key_slots,
                        passphrase,
                    )
                    .map_err(|e| match e {
                        crypto::CryptoError::InvalidPassphrase => {
                            AppError::new(ErrorCode::SyncPassphraseInvalid)
                        }
                        _ => AppError::new(ErrorCode::SyncCorruptData),
                    })
                    .and_then(|dek| {
                        validate_remote_document(&doc, &dek)?;
                        Ok(dek)
                    }) {
                        Ok(dek) => dek,
                        Err(err) => {
                            self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                                backend: Some(backend_diag),
                                operation: E2eeSyncOperation::SetupOrUnlock,
                                code: err.code,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                            });
                            return Err(err);
                        }
                    }
                };

                let already_bound_same_vault =
                    state_row.vault_id.as_deref() == Some(doc.vault_id.as_str());
                let stale_warning = is_stale_device(
                    state_row.last_synced_hlc.as_deref(),
                    &doc.tombstone_gc_watermark_hlc,
                );

                let has_local_accounts = {
                    let service = self.upgrade_service()?;
                    let svc = lock_service(&service);
                    !svc.storage().export_synced_accounts()?.is_empty()
                };

                // First time connecting to an existing remote vault when local data exists:
                // return a Dry-Run preview so the user can choose Merge / PreferRemote / PreferLocal.
                if !already_bound_same_vault && has_local_accounts && req.confirm_merge.is_none() {
                    let preview = {
                        let service = self.upgrade_service()?;
                        let svc = lock_service(&service);
                        preview_remote_document(&svc, &doc, &dek, stale_warning)?
                    };
                    return Ok(E2eeSetupOrUnlockOutcome::NeedsMergeConfirmation { preview });
                }

                let repacked_after_recovery = if recovery_key.is_some() {
                    // Push the re-wrapped passphrase slot first: if the backend rejects the
                    // update, local binding and accounts remain completely untouched.
                    match self
                        .push_rewrapped_slot(
                            &*transport,
                            doc.clone(),
                            remote_raw.etag.clone(),
                            remote_raw.updated_at.clone(),
                            &dek,
                            passphrase,
                        )
                        .await
                    {
                        Ok(res) => Some(res),
                        Err(err) => {
                            self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                                backend: Some(backend_diag),
                                operation: E2eeSyncOperation::SetupOrUnlock,
                                code: err.code,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                            });
                            return Err(err);
                        }
                    }
                } else {
                    None
                };

                let snapshot_slots = repacked_after_recovery
                    .as_ref()
                    .map(|(repacked, _)| repacked.key_slots.clone())
                    .unwrap_or_else(|| doc.key_slots.clone());

                // Write local safety snapshot before first merge using the unlocked vault's
                // key slots (zero redundant Argon2id KDF cost).
                if !already_bound_same_vault && has_local_accounts {
                    let service = self.upgrade_service()?;
                    let svc = lock_service(&service);
                    let settings = self.settings_store();
                    let _ = write_local_safety_snapshot_with_vault_slots(
                        &svc,
                        &settings,
                        &*self.secrets,
                        &self.data_dir,
                        &doc.vault_id,
                        &dek,
                        snapshot_slots,
                    );
                }

                self.secrets.set(
                    &dek_secret_key(&doc.vault_id),
                    &SecretValue::new(dek.to_secret_string().to_string()),
                )?;
                {
                    let service = self.upgrade_service()?;
                    let svc = lock_service(&service);
                    let mut row = svc.storage().ensure_e2ee_sync_state()?;
                    if !already_bound_same_vault {
                        if let Some(old_vid) = row.vault_id.take() {
                            let _ = self.secrets.delete(&dek_secret_key(&old_vid));
                        }
                        row.config.account_id_aliases.clear();
                        row.config.pending_rebound_accounts.clear();
                        row.config.profiles_projection = None;
                        row.config.account_groups_projection = None;
                        row.config.pref_opaque_fields.clear();
                        row.config.ai_opaque = None;
                        row.last_remote_etag = None;
                        row.last_remote_updated_at = None;
                        row.last_synced_hlc = None;
                        svc.storage().reset_e2ee_vault_tracking()?;
                    }
                    row.vault_id = Some(doc.vault_id.clone());
                    svc.storage().save_e2ee_sync_state(&row)?;
                }

                // Do not call `record_repack` before `run_sync_internal_locked`: recording the
                // repacked ETag early would let subsequent background syncs skip the initial pull
                // if `run_sync_internal_locked` fails transiently. `execute_sync_loop` records
                // the final ETag/timestamp once remote records have actually been pulled.
                let strategy = req.confirm_merge.unwrap_or(E2eeMergeStrategy::Merge);
                Box::pin(self.run_sync_internal_locked(
                    true,
                    strategy,
                    !already_bound_same_vault,
                    E2eeSyncOperation::SetupOrUnlock,
                ))
                .await?;
                let status = self.status()?;
                Ok(E2eeSetupOrUnlockOutcome::Ready {
                    status: Box::new(status),
                    created_new_vault: false,
                    recovery_key: None,
                })
            }
        }
    }

    async fn push_initial_vault_locked(
        &self,
        dek: &VaultDek,
        vault_id: &str,
        key_slots: Vec<crypto::KeySlot>,
    ) -> Result<(), AppError> {
        let state_row = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            svc.storage().ensure_e2ee_sync_state()?
        };
        let backend = state_row
            .config
            .backend
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::SyncNotConfigured))?;
        let route = self.build_route(&state_row.config.route, None)?;
        let transport = self
            .build_transport(&backend, &route, CredentialSource::Stored)
            .await?;

        let now_ms = now_utc_ms();
        let settings = self.settings_store();
        let no_aliases = BTreeMap::new();
        let collected = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            collect_local_records(
                &svc,
                &settings,
                &*self.secrets,
                dek,
                vault_id,
                &state_row.config.categories,
                &no_aliases,
                now_ms,
                ProfileTransfer::Cloud(None),
            )?
        };

        let (inline_blobs, skipped_count) = self
            .upload_blobs_for_transport(&*transport, dek, vault_id, &collected.blobs)
            .await?;

        let doc = finalize_document(
            dek,
            vault_id.to_owned(),
            HlcTimestamp::zero().encode(),
            Some(now_ms),
            now_ms,
            state_row.device_id.clone(),
            E2eeDocumentSource::CloudSync,
            key_slots,
            collected.records.clone(),
            inline_blobs,
        )?;
        let bytes = serde_json::to_vec(&doc).map_err(|_| AppError::new(ErrorCode::Internal))?;
        let outcome = transport
            .put_document(bytes, PutCondition::CreateNew)
            .await
            .map_err(|e| self.map_transport_err(e))?;

        let no_applied = std::collections::HashSet::new();
        self.record_push_success(
            &collected.records,
            &collected.payload_hashes,
            &no_applied,
            &collected.updated_hlc,
            outcome,
            skipped_count,
            StoredRemoteMeta {
                app_version: doc.app_version,
                updated_by_device: Some(doc.updated_by_device),
                updated_at_ms: Some(doc.updated_at_ms),
            },
        )?;
        Ok(())
    }

    pub async fn change_passphrase(
        &self,
        req: E2eeChangePassphraseRequest,
    ) -> Result<E2eeSyncStatus, AppError> {
        let started = Instant::now();
        let new_pw = req.new_passphrase.expose_secret();
        if new_pw.is_empty() {
            return Err(AppError::validation("newPassphrase"));
        }
        let _guard = self.sync_lock.lock().await;
        let (transport, backend, remote_raw) = match self.fetch_remote_document().await {
            Ok(tuple) => tuple,
            Err(err) => {
                self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                    backend: None,
                    operation: E2eeSyncOperation::ChangePassphrase,
                    code: err.code,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
                return Err(err);
            }
        };
        let backend_diag = diag_backend(&backend);
        let res: Result<E2eeSyncStatus, AppError> = async {
            let doc = parse_remote_document(&remote_raw.bytes)?;

            // Unwrap DEK either from supplied current_passphrase or cached local DEK.
            let dek = if let Some(curr) = req.current_passphrase.as_ref() {
                unwrap_dek_with_passphrase(
                    &doc.vault_id,
                    doc.format_version,
                    &doc.key_slots,
                    curr.expose_secret(),
                )
                .map_err(|_| AppError::new(ErrorCode::SyncPassphraseInvalid))?
            } else {
                let cached = self
                    .secrets
                    .get(&dek_secret_key(&doc.vault_id))?
                    .ok_or_else(|| AppError::new(ErrorCode::SyncLocked))?;
                VaultDek::from_secret_string(cached.expose_secret())
                    .map_err(|_| AppError::new(ErrorCode::SyncLocked))?
            };
            validate_remote_document(&doc, &dek)?;
            let (repacked, put_outcome) = self
                .push_rewrapped_slot(
                    &*transport,
                    doc,
                    remote_raw.etag,
                    remote_raw.updated_at,
                    &dek,
                    new_pw,
                )
                .await?;
            self.record_repack(repacked, put_outcome)?;

            let status = self.status()?;
            self.emit_status(status.clone(), 0, None);
            Ok(status)
        }
        .await;
        if let Err(ref err) = res {
            self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                backend: Some(backend_diag),
                operation: E2eeSyncOperation::ChangePassphrase,
                code: err.code,
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }
        res
    }

    /// Returns the vault key as a recovery phrase after checking the passphrase.
    ///
    /// The phrase is derived on demand from the unlocked key, so nothing extra is
    /// stored and every device shows the same words for the same vault.
    pub async fn recovery_key(
        &self,
        req: E2eeRecoveryKeyRequest,
    ) -> Result<E2eeRecoveryKey, AppError> {
        let passphrase = req.passphrase.expose_secret();
        if passphrase.is_empty() {
            return Err(AppError::validation("passphrase"));
        }
        let _guard = self.sync_lock.lock().await;
        let (_transport, _backend, remote_raw) = self.fetch_remote_document().await?;
        let doc = parse_remote_document(&remote_raw.bytes)?;
        let dek = unwrap_dek_with_passphrase(
            &doc.vault_id,
            doc.format_version,
            &doc.key_slots,
            passphrase,
        )
        .map_err(|_| AppError::new(ErrorCode::SyncPassphraseInvalid))?;
        validate_remote_document(&doc, &dek)?;
        Ok(E2eeRecoveryKey {
            words: encode_recovery_key(&dek)
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        })
    }

    /// Sets a new sync passphrase using the recovery phrase instead of the old one.
    ///
    /// The phrase unwraps nothing by itself, so the derived key is checked
    /// against the document MAC before any local state changes. Joining a vault
    /// this device is not bound to is only allowed when there is no local data:
    /// anything else needs the merge preview in `setup_or_unlock`, which this
    /// call cannot ask for.
    pub async fn reset_passphrase(
        &self,
        req: E2eeResetPassphraseRequest,
    ) -> Result<E2eeSyncStatus, AppError> {
        let started = Instant::now();
        let new_pw = req.new_passphrase.expose_secret();
        if new_pw.is_empty() {
            return Err(AppError::validation("newPassphrase"));
        }
        let _guard = self.sync_lock.lock().await;
        let (transport, backend, remote_raw) = match self.fetch_remote_document().await {
            Ok(tuple) => tuple,
            Err(err) => {
                self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                    backend: None,
                    operation: E2eeSyncOperation::ResetPassphrase,
                    code: err.code,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
                return Err(err);
            }
        };
        let backend_diag = diag_backend(&backend);
        let setup_res: Result<bool, AppError> = async {
            let doc = parse_remote_document(&remote_raw.bytes)?;
            let dek = decode_recovery_key(req.recovery_key.expose_secret())
                .map_err(|_| AppError::new(ErrorCode::SyncRecoveryKeyInvalid))?;
            validate_remote_document(&doc, &dek)
                .map_err(|_| AppError::new(ErrorCode::SyncRecoveryKeyInvalid))?;

            let (already_bound, bound_elsewhere, has_local_accounts) = {
                let service = self.upgrade_service()?;
                let svc = lock_service(&service);
                let vault_id = svc.storage().ensure_e2ee_sync_state()?.vault_id;
                let bound = vault_id.as_deref() == Some(doc.vault_id.as_str());
                (
                    bound,
                    vault_id.is_some() && !bound,
                    !svc.storage().export_synced_accounts()?.is_empty(),
                )
            };
            if bound_elsewhere || (!already_bound && has_local_accounts) {
                return Err(AppError::new(ErrorCode::SyncRecoveryKeyVaultMismatch));
            }

            // Push first: if the backend rejects the new slot, this device must stay
            // locked against the old one instead of claiming to be unlocked.
            let (repacked, put_outcome) = self
                .push_rewrapped_slot(
                    &*transport,
                    doc,
                    remote_raw.etag,
                    remote_raw.updated_at,
                    &dek,
                    new_pw,
                )
                .await?;
            self.secrets.set(
                &dek_secret_key(&repacked.vault_id),
                &SecretValue::new(dek.to_secret_string().to_string()),
            )?;
            if !already_bound {
                let service = self.upgrade_service()?;
                let svc = lock_service(&service);
                let mut row = svc.storage().ensure_e2ee_sync_state()?;
                row.config.account_id_aliases.clear();
                row.config.pending_rebound_accounts.clear();
                row.config.profiles_projection = None;
                row.config.account_groups_projection = None;
                row.config.pref_opaque_fields.clear();
                row.config.ai_opaque = None;
                row.last_remote_etag = None;
                row.last_remote_updated_at = None;
                row.last_synced_hlc = None;
                row.vault_id = Some(repacked.vault_id.clone());
                svc.storage().reset_e2ee_vault_tracking()?;
                svc.storage().save_e2ee_sync_state(&row)?;
            }
            self.record_repack(repacked, put_outcome)?;
            Ok(already_bound)
        }
        .await;
        let already_bound = match setup_res {
            Ok(b) => b,
            Err(err) => {
                self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                    backend: Some(backend_diag),
                    operation: E2eeSyncOperation::ResetPassphrase,
                    code: err.code,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
                return Err(err);
            }
        };

        // Joining for the first time adopts the remote records as the baseline,
        // exactly like `setup_or_unlock` does on an empty device.
        if !already_bound {
            Box::pin(self.run_sync_internal_locked(
                true,
                E2eeMergeStrategy::Merge,
                true,
                E2eeSyncOperation::ResetPassphrase,
            ))
            .await?;
        }

        let status = self.status()?;
        self.emit_status(status.clone(), 0, None);
        Ok(status)
    }

    async fn fetch_remote_document(
        &self,
    ) -> Result<
        (
            Box<dyn SyncTransport>,
            StoredBackendConfig,
            transport::RemoteDocument,
        ),
        AppError,
    > {
        let state_row = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            svc.storage().ensure_e2ee_sync_state()?
        };
        let backend = state_row
            .config
            .backend
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::SyncNotConfigured))?;
        let route = self.build_route(&state_row.config.route, None)?;
        let transport = self
            .build_transport(&backend, &route, CredentialSource::Stored)
            .await?;
        let remote_raw = transport
            .fetch_document()
            .await
            .map_err(|e| self.map_transport_err(e))?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        Ok((transport, backend, remote_raw))
    }

    /// Re-wraps the vault key with `new_passphrase` and pushes the document with
    /// CAS conflict retry, concurrent passphrase-slot protection, and broken
    /// conditional-proxy escape. Records are never re-encrypted: only the slot
    /// around the key changes.
    ///
    /// Local state is left untouched: the caller binds this device only after
    /// the backend accepted the new slot, so a failed push never leaves the
    /// device unlocked against a document that still holds the old passphrase.
    async fn push_rewrapped_slot(
        &self,
        transport: &dyn SyncTransport,
        initial_doc: SyncDocument,
        initial_etag: Option<String>,
        initial_updated_at: Option<String>,
        dek: &VaultDek,
        new_passphrase: &str,
    ) -> Result<(RepackedDocument, transport::PutOutcome), AppError> {
        let state_row = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            svc.storage().ensure_e2ee_sync_state()?
        };
        let expected_vault_id = initial_doc.vault_id.clone();
        let expected_format_version = initial_doc.format_version;
        let initial_passphrase_slot: Option<(String, String)> = initial_doc
            .key_slots
            .iter()
            .find(|s| s.kind == "passphrase")
            .map(|s| (s.kdf.salt_b64.clone(), s.wrapped_dek_b64.clone()));
        let was_caught_up_at_start = state_row.vault_id.as_deref()
            == Some(expected_vault_id.as_str())
            && ((initial_etag.is_some() && state_row.last_remote_etag == initial_etag)
                || (initial_etag.is_none()
                    && state_row.last_remote_etag.is_none()
                    && initial_updated_at.is_some()
                    && state_row.last_remote_updated_at == initial_updated_at));

        // Derive the new Argon2id passphrase slot once outside the CAS retry loop.
        let new_slot = wrap_dek_with_passphrase(
            &expected_vault_id,
            expected_format_version,
            "slot_primary",
            new_passphrase,
            dek,
            KdfParams::generate_default().map_err(|_| AppError::new(ErrorCode::Internal))?,
        )
        .map_err(|_| AppError::new(ErrorCode::Internal))?;

        let mut current_doc = initial_doc;
        let mut current_etag = initial_etag;
        let mut last_conflict_etag: Option<String> = None;

        for attempt in 0..MAX_CONFLICT_RETRIES {
            if attempt > 0 {
                let remote_raw = transport
                    .fetch_document()
                    .await
                    .map_err(|e| self.map_transport_err(e))?
                    .ok_or_else(|| AppError::new(ErrorCode::SyncRemoteConflict))?;
                let fetched_doc = parse_remote_document(&remote_raw.bytes)?;
                if fetched_doc.vault_id != expected_vault_id
                    || fetched_doc.format_version != expected_format_version
                {
                    return Err(AppError::new(ErrorCode::SyncRemoteConflict));
                }
                validate_remote_document(&fetched_doc, dek)?;
                // Guard against concurrent passphrase rotation on another device: if
                // the remote passphrase slot already changed, never overwrite it silently.
                let fetched_passphrase_slot: Option<(String, String)> = fetched_doc
                    .key_slots
                    .iter()
                    .find(|s| s.kind == "passphrase")
                    .map(|s| (s.kdf.salt_b64.clone(), s.wrapped_dek_b64.clone()));
                if fetched_passphrase_slot != initial_passphrase_slot {
                    return Err(AppError::new(ErrorCode::SyncRemoteConflict));
                }
                current_doc = fetched_doc;
                current_etag = remote_raw.etag;
            }

            current_doc.key_slots.retain(|s| s.kind != "passphrase");
            current_doc.key_slots.insert(0, new_slot.clone());
            let now_ms = now_utc_ms();
            current_doc.updated_at_ms = now_ms;
            current_doc.updated_by_device = state_row.device_id.clone();
            current_doc.app_version = Some(CURRENT_APP_VERSION.to_owned());
            if current_doc.created_at_ms.is_none() {
                current_doc.created_at_ms = Some(now_ms);
            }
            if current_doc.source_kind.is_none() {
                current_doc.source_kind = Some(E2eeDocumentSource::CloudSync);
            }
            let meta = DocumentEnvelopeMeta {
                app_version: current_doc.app_version.as_deref(),
                created_at_ms: current_doc.created_at_ms,
                source_kind: current_doc.source_kind,
            };
            current_doc.document_mac_b64 = compute_document_mac(
                dek,
                current_doc.format_version,
                &current_doc.vault_id,
                &current_doc.tombstone_gc_watermark_hlc,
                &meta,
                &current_doc.records,
            )
            .map_err(|_| AppError::new(ErrorCode::Internal))?;

            let bytes =
                serde_json::to_vec(&current_doc).map_err(|_| AppError::new(ErrorCode::Internal))?;
            let condition = match current_etag.as_deref() {
                Some(tag) if last_conflict_etag.as_deref() == Some(tag) => {
                    PutCondition::Unconditional
                }
                Some(tag) => PutCondition::IfMatch(tag),
                None => PutCondition::Unconditional,
            };
            match transport.put_document(bytes, condition).await {
                Ok(put_outcome) => {
                    let repacked = RepackedDocument {
                        vault_id: current_doc.vault_id.clone(),
                        app_version: current_doc.app_version,
                        updated_by_device: current_doc.updated_by_device,
                        updated_at_ms: current_doc.updated_at_ms,
                        key_slots: current_doc.key_slots,
                        can_advance_remote_watermark: attempt == 0 && was_caught_up_at_start,
                    };
                    return Ok((repacked, put_outcome));
                }
                Err(SyncTransportError::Conflict) if attempt + 1 < MAX_CONFLICT_RETRIES => {
                    last_conflict_etag = current_etag.clone();
                    continue;
                }
                Err(err) => return Err(self.map_transport_err(err)),
            }
        }
        Err(AppError::new(ErrorCode::SyncRemoteConflict))
    }

    /// Records the version token and diagnostic metadata of a pushed document.
    ///
    /// When repacking operated on a remote revision containing unapplied foreign
    /// records (`!can_advance_remote_watermark`), clears stored remote watermarks
    /// so the next probe/sync pulls those foreign records instead of skipping them.
    fn record_repack(
        &self,
        repacked: RepackedDocument,
        put_outcome: transport::PutOutcome,
    ) -> Result<(), AppError> {
        let service = self.upgrade_service()?;
        let svc = lock_service(&service);
        let mut row = svc.storage().ensure_e2ee_sync_state()?;
        if repacked.can_advance_remote_watermark {
            row.last_remote_etag = put_outcome.etag;
            row.last_remote_updated_at = put_outcome.updated_at;
        } else {
            row.last_remote_etag = None;
            row.last_remote_updated_at = None;
        }
        row.config.last_remote_meta = Some(StoredRemoteMeta {
            app_version: repacked.app_version,
            updated_by_device: Some(repacked.updated_by_device),
            updated_at_ms: Some(repacked.updated_at_ms),
        });
        svc.storage().save_e2ee_sync_state(&row)?;
        Ok(())
    }

    pub fn lock(&self) -> Result<E2eeSyncStatus, AppError> {
        self.config_epoch.fetch_add(1, Ordering::SeqCst);
        let state_row = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            svc.storage().ensure_e2ee_sync_state()?
        };
        if let Some(vid) = state_row.vault_id.as_deref() {
            let _ = self.secrets.delete(&dek_secret_key(vid));
        }
        let status = self.status()?;
        self.emit_status(status.clone(), 0, None);
        Ok(status)
    }

    pub fn disconnect(&self) -> Result<E2eeSyncStatus, AppError> {
        self.config_epoch.fetch_add(1, Ordering::SeqCst);
        let state_row = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            svc.storage().ensure_e2ee_sync_state()?
        };
        if let Some(vid) = state_row.vault_id.as_deref() {
            let _ = self.secrets.delete(&dek_secret_key(vid));
        }
        let _ = self.secrets.delete(BACKEND_CREDENTIAL_SECRET);
        let _ = self.secrets.delete(SYNC_ROUTE_PROXY_PASSWORD_SECRET);

        {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            let mut row = svc.storage().ensure_e2ee_sync_state()?;
            row.vault_id = None;
            row.config.backend = None;
            row.config.auto_sync = false;
            row.config.last_remote_meta = None;
            row.config.account_id_aliases.clear();
            row.config.pending_rebound_accounts.clear();
            row.config.profiles_projection = None;
            row.config.account_groups_projection = None;
            row.config.pref_opaque_fields.clear();
            row.config.ai_opaque = None;
            row.last_remote_etag = None;
            row.last_remote_updated_at = None;
            row.last_synced_hlc = None;
            row.last_sync_at = None;
            row.last_error_code = None;
            row.skipped_attachments_count = 0;
            svc.storage().reset_e2ee_vault_tracking()?;
            svc.storage().save_e2ee_sync_state(&row)?;
        }
        if let Ok(mut rt) = self.runtime_status.lock() {
            rt.last_error = None;
            rt.last_rate_limit_retry_after = None;
            rt.had_sync_failure = false;
            rt.debouncing = false;
        }
        let status = self.status()?;
        self.emit_status(status.clone(), 0, None);
        Ok(status)
    }

    pub async fn run_now(&self) -> Result<E2eeSyncStatus, AppError> {
        if let Ok(guard) = self.scheduler.lock()
            && let Some(sched) = guard.as_ref()
        {
            sched.reset_backoff();
        }
        self.run_sync_internal(
            true,
            E2eeMergeStrategy::Merge,
            false,
            E2eeSyncOperation::ManualSync,
        )
        .await?;
        self.status()
    }

    /// Replaces enabled local configuration categories with the remote vault's snapshot,
    /// discarding uncommitted local config edits and saving a pre-restore local `.mailxbak`
    /// safety snapshot first. Never deletes local cached mail, drafts, or local accounts.
    pub async fn restore_from_remote(&self) -> Result<E2eeSyncStatus, AppError> {
        let started = Instant::now();
        if let Ok(guard) = self.scheduler.lock()
            && let Some(sched) = guard.as_ref()
        {
            sched.reset_backoff();
        }
        let _guard = self.sync_lock.lock().await;
        let mut state_row = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            svc.storage().ensure_e2ee_sync_state()?
        };
        let backend = state_row
            .config
            .backend
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::SyncNotConfigured))?;
        let backend_diag = diag_backend(&backend);
        let vault_id = state_row
            .vault_id
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::SyncLocked))?;
        let dek = self.load_cached_dek(&vault_id)?;
        let route = self.build_route(&state_row.config.route, None)?;
        let transport = self
            .build_transport(&backend, &route, CredentialSource::Stored)
            .await?;

        let had_prior_failure = state_row.last_error_code.is_some()
            || self
                .runtime_status
                .lock()
                .ok()
                .is_some_and(|rt| rt.had_sync_failure || rt.last_error.is_some());
        if let Ok(mut rt) = self.runtime_status.lock() {
            rt.syncing = true;
            rt.last_error = None;
        }
        let syncing_guard = SyncingGuard(&self.runtime_status);
        if let Ok(st) = self.status() {
            self.emit_status(st, 0, None);
        }

        let result: Result<SyncApplyResult, AppError> = async {
            let remote_raw = transport
                .fetch_document()
                .await
                .map_err(|e| self.map_transport_err(e))?
                .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
            let doc = parse_remote_document(&remote_raw.bytes)?;
            validate_remote_document(&doc, &dek)?;

            let settings = self.settings_store();
            {
                let service = self.upgrade_service()?;
                let svc = lock_service(&service);
                let _ = write_local_safety_snapshot_with_vault_slots(
                    &svc,
                    &settings,
                    &*self.secrets,
                    &self.data_dir,
                    &doc.vault_id,
                    &dek,
                    doc.key_slots.clone(),
                );
            }

            self.reconcile_remote_account_aliases(&mut state_row, &doc, &dek, &vault_id);

            let categories = state_row.config.categories.clone();
            let mut winners: Vec<(String, model::SyncRecordEnvelope)> = Vec::new();
            let mut passthrough: Vec<(String, model::SyncRecordEnvelope)> = Vec::new();
            let mut next_hlc =
                HlcTimestamp::parse(&state_row.last_hlc).unwrap_or_else(HlcTimestamp::zero);
            let now_ms = now_utc_ms();

            for (key, env) in &doc.records {
                if let Some(parsed) = HlcTimestamp::parse(&env.hlc)
                    && let Ok(advanced) =
                        HlcTimestamp::receive(&next_hlc, &parsed, now_ms, &state_row.device_id)
                {
                    next_hlc = advanced;
                }
                if !record_kinds::is_known(&env.kind)
                    || env.schema_version > collector::CURRENT_SCHEMA_VERSION
                {
                    passthrough.push((key.clone(), env.clone()));
                } else if record_kinds::enabled_by(&env.kind, &categories) {
                    winners.push((key.clone(), env.clone()));
                }
            }

            let mut decrypted_blobs = BTreeMap::new();
            for (blob_id, inline) in &doc.inline_blobs {
                if let Ok(enc) = B64.decode(&inline.data_b64)
                    && let Ok(plain) = decrypt_blob(&dek, &vault_id, blob_id, &enc)
                {
                    decrypted_blobs.insert(blob_id.clone(), plain);
                }
            }
            if transport.supports_external_blobs() {
                let needed_hashes = self.collect_needed_blob_hashes(&dek, &vault_id, &winners);
                for blob_id in needed_hashes {
                    if decrypted_blobs.contains_key(&blob_id) {
                        continue;
                    }
                    if let Ok(Some(enc)) = transport.get_blob(&blob_id).await
                        && let Ok(plain) = decrypt_blob(&dek, &vault_id, &blob_id, &enc)
                    {
                        decrypted_blobs.insert(blob_id, plain);
                    }
                }
            }

            let remote_has_pref_offline = doc
                .records
                .get("pref_offline:singleton")
                .is_some_and(|env| !env.deleted);
            let service = self.upgrade_service()?;
            let mut svc = lock_service(&service);
            // Clear stale pending rows for enabled categories BEFORE applying remote
            // winners so freshly deferred rows (e.g. awaiting IMAP folder discovery or
            // OpenPGP secret key import) are preserved for future replay.
            for (pending_key, pending_env) in svc.storage().list_e2ee_pending()? {
                if record_kinds::enabled_by(&pending_env.kind, &categories) {
                    svc.storage().delete_e2ee_pending(&pending_key)?;
                }
            }
            let mut cleared_opaque_keys: Vec<String> = Vec::new();
            for key in state_row.config.pref_opaque_fields.keys() {
                let kind = key.split_once(':').map(|(k, _)| k).unwrap_or(key.as_str());
                if record_kinds::enabled_by(kind, &categories) {
                    cleared_opaque_keys.push(key.clone());
                }
            }
            let report = apply_remote_winners(
                &mut svc,
                &settings,
                &*self.secrets,
                &dek,
                &vault_id,
                &winners,
                &decrypted_blobs,
                &categories,
                &state_row.config.account_id_aliases,
                ProfileTransfer::Cloud(Some(&doc.records)),
                remote_has_pref_offline,
            )?;
            if !cleared_opaque_keys.is_empty()
                || (categories.preferences && state_row.config.ai_opaque.is_some())
            {
                let winner_keys: std::collections::HashSet<&str> = winners
                    .iter()
                    .filter(|(_, env)| !env.deleted)
                    .map(|(k, _)| k.as_str())
                    .collect();
                let mut latest = svc.storage().ensure_e2ee_sync_state()?;
                let mut changed = false;
                for key in &cleared_opaque_keys {
                    if !winner_keys.contains(key.as_str())
                        && latest.config.pref_opaque_fields.remove(key).is_some()
                    {
                        changed = true;
                    }
                }
                if categories.preferences
                    && !winner_keys.contains("pref_ai:singleton")
                    && latest.config.ai_opaque.take().is_some()
                {
                    changed = true;
                }
                if changed {
                    svc.storage().save_e2ee_sync_state(&latest)?;
                }
            }

            let is_live_in_remote =
                |key: &str| doc.records.get(key).is_some_and(|env| !env.deleted);
            let map_acct = |local_id: &str| -> String {
                state_row
                    .config
                    .account_id_aliases
                    .get(local_id)
                    .cloned()
                    .unwrap_or_else(|| local_id.to_owned())
            };
            let meta_key = crypto::derive_meta_key(&dek, &vault_id)
                .map_err(|_| AppError::new(ErrorCode::Internal))?;

            if categories.accounts {
                for (ident, _) in svc.storage().export_synced_identities()? {
                    let key = format!("{}:{}", record_kinds::SENDER_IDENTITY, ident.id);
                    if !is_live_in_remote(&key) {
                        svc.storage_mut().delete_synced_identity(&ident.id)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for dismissal in svc.storage().export_synced_identity_dismissals()? {
                    let vault_acct = map_acct(&dismissal.account_id);
                    let natural =
                        format!("{vault_acct}:{}", dismissal.address.to_ascii_lowercase());
                    let rec_id = crypto::hmac_record_id(
                        &meta_key,
                        record_kinds::IDENTITY_DISMISSAL,
                        &natural,
                    );
                    let key = format!("{}:{rec_id}", record_kinds::IDENTITY_DISMISSAL);
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_identity_dismissal(
                            &dismissal.account_id,
                            &dismissal.address,
                        )?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for target in svc.storage().export_synced_sent_folder_targets()? {
                    let target_for_key = if target.scope == "account" {
                        map_acct(&target.target_id)
                    } else {
                        target.target_id.clone()
                    };
                    let key = format!(
                        "{}:{}:{target_for_key}",
                        record_kinds::SENT_FOLDER_TARGET,
                        target.scope
                    );
                    if !is_live_in_remote(&key) {
                        svc.storage()
                            .delete_synced_sent_folder_target(&target.scope, &target.target_id)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for ov in svc.storage().export_synced_folder_role_overrides()? {
                    let key = format!(
                        "{}:{}:{}",
                        record_kinds::FOLDER_ROLE_OVERRIDE,
                        map_acct(&ov.account_id),
                        ov.role
                    );
                    if !is_live_in_remote(&key) {
                        svc.storage_mut()
                            .delete_synced_folder_role_override(&ov.account_id, &ov.role)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                let now_restore = now_rfc3339();
                for fp in svc.storage().export_synced_folder_prefs()? {
                    let rec_id = crypto::hmac_record_id(
                        &meta_key,
                        record_kinds::FOLDER_PREF,
                        &format!("{}\n{}", map_acct(&fp.account_id), fp.remote_name),
                    );
                    let key = format!("{}:{rec_id}", record_kinds::FOLDER_PREF);
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_folder_pref(
                            &fp.account_id,
                            &fp.remote_name,
                            &now_restore,
                        )?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
            }

            if categories.compose_assets {
                for sig in svc.storage().export_synced_signatures()? {
                    let key = format!("{}:{}", record_kinds::SIGNATURE, sig.id);
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_signature(&sig.id)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for binding in svc.storage().export_synced_signature_bindings()? {
                    let target_for_key = if binding.scope == "account" {
                        map_acct(&binding.target_id)
                    } else {
                        binding.target_id.clone()
                    };
                    let key = format!(
                        "{}:{}:{}",
                        record_kinds::SIGNATURE_BINDING,
                        binding.scope,
                        target_for_key
                    );
                    if !is_live_in_remote(&key) {
                        svc.storage()
                            .delete_synced_signature_binding(&binding.scope, &binding.target_id)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for binding in svc.storage().export_synced_reply_signature_bindings()? {
                    let target_for_key = if binding.scope == "account" {
                        map_acct(&binding.target_id)
                    } else {
                        binding.target_id.clone()
                    };
                    let key = format!(
                        "{}:{}:{}",
                        record_kinds::SIGNATURE_REPLY_BINDING,
                        binding.scope,
                        target_for_key
                    );
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_reply_signature_binding(
                            &binding.scope,
                            &binding.target_id,
                        )?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for tmpl in svc.storage().export_synced_templates()? {
                    let key = format!("{}:{}", record_kinds::TEMPLATE, tmpl.id);
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_template(&tmpl.id)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for binding in svc.storage().export_synced_template_bindings()? {
                    let target_for_key = if binding.scope == "account" {
                        binding
                            .target_id
                            .as_deref()
                            .map(map_acct)
                            .unwrap_or_else(|| "global".to_owned())
                    } else {
                        binding
                            .target_id
                            .clone()
                            .unwrap_or_else(|| "global".to_owned())
                    };
                    let key = format!(
                        "{}:{}:{}:{}",
                        record_kinds::TEMPLATE_BINDING,
                        binding.scope,
                        target_for_key,
                        binding.kind
                    );
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_template_binding(
                            &binding.scope,
                            binding.target_id.as_deref(),
                            &binding.kind,
                        )?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
            }

            if categories.organize {
                for cat in svc.storage().export_synced_mail_categories()? {
                    let key = format!("{}:{}", record_kinds::MAIL_CATEGORY, cat.id);
                    if !is_live_in_remote(&key) {
                        svc.storage_mut().delete_synced_mail_category(&cat.id)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for tag in svc.storage().export_synced_mail_tags()? {
                    let key = format!("{}:{}", record_kinds::MAIL_TAG, tag.id);
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_mail_tag(&tag.id)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for binding in svc.storage().export_synced_message_tags()? {
                    let mapped = map_acct(&binding.account_id);
                    let rec_id = crypto::hmac_record_id(
                        &meta_key,
                        record_kinds::MESSAGE_TAG,
                        &format!("{mapped}\n{}", binding.message_id),
                    );
                    let key = format!("{}:{rec_id}", record_kinds::MESSAGE_TAG);
                    if !is_live_in_remote(&key) {
                        svc.storage()
                            .delete_synced_message_tag(&binding.account_id, &binding.message_id)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for rule in svc.storage().export_synced_sender_rules()? {
                    let rec_id = crypto::hmac_record_id(
                        &meta_key,
                        record_kinds::SENDER_RULE,
                        &rule.address.to_ascii_lowercase(),
                    );
                    let key = format!("{}:{rec_id}", record_kinds::SENDER_RULE);
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_sender_rule(&rule.address)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for mail_rule in svc.storage().export_synced_mail_rules()? {
                    let key = format!("{}:{}", record_kinds::MAIL_RULE, mail_rule.id);
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_mail_rule(&mail_rule.id)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
            }

            if categories.contacts {
                for contact in svc.storage().export_synced_contacts()? {
                    let key = format!("{}:{}", record_kinds::CONTACT, contact.id);
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_contact(&contact.id)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for group in svc.storage().export_synced_contact_groups()? {
                    let key = format!("{}:{}", record_kinds::CONTACT_GROUP, group.id);
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_contact_group(&group.id)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for agg in svc.storage().export_synced_contact_aggregations()? {
                    let rec_id = crypto::hmac_record_id(
                        &meta_key,
                        record_kinds::CONTACT_AGGREGATION,
                        &format!(
                            "{}\n{}",
                            agg.address.to_ascii_lowercase(),
                            agg.sender_name_key
                        ),
                    );
                    let key = format!("{}:{rec_id}", record_kinds::CONTACT_AGGREGATION);
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_contact_aggregation(
                            &agg.address,
                            &agg.sender_name_key,
                        )?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for addr in svc.storage().export_synced_contact_suppressions()? {
                    let rec_id = crypto::hmac_record_id(
                        &meta_key,
                        record_kinds::CONTACT_SUPPRESSION,
                        &addr.to_ascii_lowercase(),
                    );
                    let key = format!("{}:{rec_id}", record_kinds::CONTACT_SUPPRESSION);
                    if !is_live_in_remote(&key) {
                        svc.storage().delete_synced_contact_suppression(&addr)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
            }

            if categories.openpgp {
                for binding in svc.storage().export_synced_openpgp_sender_keys()? {
                    let rec_id = crypto::hmac_record_id(
                        &meta_key,
                        record_kinds::OPENPGP_SENDER_KEY,
                        &binding.address.to_ascii_lowercase(),
                    );
                    let key = format!("{}:{rec_id}", record_kinds::OPENPGP_SENDER_KEY);
                    if !is_live_in_remote(&key) {
                        svc.storage_mut()
                            .delete_synced_openpgp_sender_key(&binding.address)?;
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
                for (fp, _, secret_opt) in svc.storage().export_synced_openpgp_keys()? {
                    let key = format!("{}:{fp}", record_kinds::OPENPGP_KEY);
                    if !is_live_in_remote(&key) {
                        if secret_opt.is_some() {
                            // Never destroy irreplaceable local OpenPGP private keys during
                            // restore from remote (pre-restore safety snapshots exclude secrets).
                            if let Some(remote_env) = doc.records.get(&key) {
                                svc.storage().upsert_e2ee_sync_record(&E2eeSyncRecordRow {
                                    record_key: key,
                                    kind: record_kinds::OPENPGP_KEY.to_owned(),
                                    record_id: fp,
                                    hlc: remote_env.hlc.clone(),
                                    deleted: true,
                                    deleted_at_ms: remote_env.deleted_at_ms,
                                    dirty: false,
                                    payload_hash: None,
                                })?;
                            }
                            continue;
                        }
                        if let Some(Some(secret_ref)) = svc.storage_mut().delete_openpgp_key(&fp)? {
                            let _ = self.secrets.delete(&secret_ref);
                        }
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
            }

            let mut offline_window_accounts = report.offline_window_account_ids;
            if categories.offline_cache {
                let now = now_rfc3339();
                for (local_acct_id, _) in svc.storage().export_account_offline_windows()? {
                    let vault_acct_id = map_acct(&local_acct_id);
                    let key = format!("{}:{vault_acct_id}", record_kinds::ACCOUNT_OFFLINE);
                    if !is_live_in_remote(&key) {
                        if svc
                            .storage()
                            .set_account_offline_window(&local_acct_id, None, &now)?
                        {
                            offline_window_accounts.push(local_acct_id);
                        }
                        svc.storage().delete_e2ee_sync_record(&key)?;
                    }
                }
            }

            // Reconcile all enabled-category tracking rows so discarded local edits
            // are never pushed back over the restored state (preserving any newly
            // deferred `e2ee_sync_pending` rows inserted during `apply_remote_winners`).
            for row in svc.storage().list_e2ee_sync_records()? {
                if record_kinds::enabled_by(&row.kind, &categories) {
                    if doc.records.contains_key(&row.record_key) {
                        if row.dirty {
                            svc.storage().clear_e2ee_record_dirty(&row.record_key)?;
                        }
                    } else {
                        svc.storage().delete_e2ee_sync_record(&row.record_key)?;
                    }
                }
            }

            svc.storage().replace_e2ee_passthrough(&passthrough)?;

            let mut row = svc.storage().ensure_e2ee_sync_state()?;
            row.last_hlc = next_hlc.encode();
            row.last_synced_hlc = Some(next_hlc.encode());
            if let Some(etag) = remote_raw.etag {
                row.last_remote_etag = Some(etag);
            }
            if let Some(updated_at) = remote_raw.updated_at {
                row.last_remote_updated_at = Some(updated_at);
            }
            row.config.last_remote_meta = Some(StoredRemoteMeta {
                app_version: doc.app_version,
                updated_by_device: Some(doc.updated_by_device),
                updated_at_ms: Some(doc.updated_at_ms),
            });
            row.last_sync_at = Some(now_rfc3339());
            row.last_error_code = None;
            svc.storage().save_e2ee_sync_state(&row)?;

            Ok((
                report.applied_records,
                report.settings_revision,
                report.affected_account_ids,
                offline_window_accounts,
            ))
        }
        .await;

        let (applied_records, settings_revision, affected_accounts, offline_window_accounts) =
            match &result {
                Ok(tuple) => (tuple.0, tuple.1, tuple.2.clone(), tuple.3.clone()),
                Err(_) => (0, None, Vec::new(), Vec::new()),
            };

        drop(syncing_guard);
        match &result {
            Ok(_) => {
                if let Ok(mut rt) = self.runtime_status.lock() {
                    rt.last_error = None;
                    rt.had_sync_failure = false;
                }
                if had_prior_failure {
                    self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncRecovery {
                        backend: backend_diag,
                        operation: E2eeSyncOperation::RestoreFromRemote,
                        applied_records,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    });
                }
            }
            Err(err) => {
                if let Ok(mut rt) = self.runtime_status.lock() {
                    rt.last_error = Some(err.clone());
                    rt.had_sync_failure = true;
                }
                if let Ok(service) = self.upgrade_service() {
                    let svc = lock_service(&service);
                    if let Ok(mut row) = svc.storage().ensure_e2ee_sync_state() {
                        row.last_error_code = Some(format!("{:?}", err.code));
                        let _ = svc.storage().save_e2ee_sync_state(&row);
                    }
                }
                self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                    backend: Some(backend_diag),
                    operation: E2eeSyncOperation::RestoreFromRemote,
                    code: err.code,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
            }
        }

        if !affected_accounts.is_empty() || !offline_window_accounts.is_empty() {
            (self.on_accounts_reconcile)(&affected_accounts, &offline_window_accounts);
        }
        if settings_revision.is_some() {
            (self.on_settings_reconcile)();
            self.rethread_notify.notify_one();
        }

        if let Ok(st) = self.status() {
            self.emit_status(st, applied_records, settings_revision);
        }

        result?;
        self.status()
    }

    /// Explicitly tombstones all `secret_*` records on the remote vault and pushes,
    /// retrying CAS conflicts up to `MAX_CONFLICT_RETRIES` with monotonic HLC advancement
    /// and broken conditional-proxy escape.
    pub async fn clear_remote_secrets(&self) -> Result<E2eeSyncStatus, AppError> {
        let started = Instant::now();
        let _guard = self.sync_lock.lock().await;
        let state_row = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            svc.storage().ensure_e2ee_sync_state()?
        };
        let backend = state_row
            .config
            .backend
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::SyncNotConfigured))?;
        let backend_diag = diag_backend(&backend);
        let vault_id = state_row
            .vault_id
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::SyncLocked))?;
        let dek = self.load_cached_dek(&vault_id)?;
        let route = self.build_route(&state_row.config.route, None)?;
        let transport = self
            .build_transport(&backend, &route, CredentialSource::Stored)
            .await?;

        let res: Result<E2eeSyncStatus, AppError> = async {
            let mut last_conflict_etag: Option<String> = None;
            let mut was_caught_up_at_start = false;

            for attempt in 0..MAX_CONFLICT_RETRIES {
                let Some(remote_raw) = transport
                    .fetch_document()
                    .await
                    .map_err(|e| self.map_transport_err(e))?
                else {
                    {
                        let service = self.upgrade_service()?;
                        let svc = lock_service(&service);
                        let mut row = svc.storage().ensure_e2ee_sync_state()?;
                        row.config.categories.secrets = false;
                        svc.storage().save_e2ee_sync_state(&row)?;
                        svc.storage()
                            .clear_disabled_e2ee_dirty_records(&row.config.categories)?;
                    }
                    let status = self.status()?;
                    self.emit_status(status.clone(), 0, None);
                    return Ok(status);
                };
                if attempt == 0 {
                    was_caught_up_at_start = (remote_raw.etag.is_some()
                        && state_row.last_remote_etag == remote_raw.etag)
                        || (remote_raw.etag.is_none()
                            && state_row.last_remote_etag.is_none()
                            && remote_raw.updated_at.is_some()
                            && state_row.last_remote_updated_at == remote_raw.updated_at);
                }

                let mut doc = parse_remote_document(&remote_raw.bytes)?;
                validate_remote_document(&doc, &dek)?;

                let now_ms = now_utc_ms();
                let mut clock =
                    HlcTimestamp::parse(&state_row.last_hlc).unwrap_or_else(HlcTimestamp::zero);
                // Advance local clock monotonically past every remote secret HLC before ticking,
                // including drifted remote timestamps so user-triggered tombstones always win.
                for env in doc.records.values() {
                    if record_kinds::is_secret(&env.kind)
                        && let Some(parsed) = HlcTimestamp::parse(&env.hlc)
                    {
                        match HlcTimestamp::receive(&clock, &parsed, now_ms, &state_row.device_id) {
                            Ok(advanced) => clock = advanced,
                            Err(_) if parsed >= clock => {
                                clock = if parsed.logical < u16::MAX {
                                    HlcTimestamp::new(
                                        parsed.physical_ms,
                                        parsed.logical + 1,
                                        &state_row.device_id,
                                    )
                                } else {
                                    HlcTimestamp::new(
                                        parsed.physical_ms.saturating_add(1),
                                        0,
                                        &state_row.device_id,
                                    )
                                };
                            }
                            Err(_) => {}
                        }
                    }
                }

                let keys: Vec<String> = doc
                    .records
                    .iter()
                    .filter(|(_, env)| record_kinds::is_secret(&env.kind) && !env.deleted)
                    .map(|(k, _)| k.clone())
                    .collect();

                let mut attempt_tombstoned_keys: Vec<(String, String, String, String)> = Vec::new();
                for key in keys {
                    if let Some(env) = doc.records.get_mut(&key) {
                        clock = HlcTimestamp::tick(&clock, now_ms, &state_row.device_id);
                        let hlc = clock.encode();
                        let (nonce_b64, ciphertext_b64) = crypto::encrypt_record(
                            &dek,
                            &vault_id,
                            &key,
                            &env.kind,
                            &env.id,
                            &hlc,
                            true,
                            env.schema_version,
                            b"",
                        )
                        .map_err(|_| AppError::new(ErrorCode::Internal))?;
                        env.hlc = hlc.clone();
                        env.deleted = true;
                        env.deleted_at_ms = Some(now_ms);
                        env.nonce_b64 = nonce_b64;
                        env.ciphertext_b64 = ciphertext_b64;
                        attempt_tombstoned_keys.push((key, env.kind.clone(), env.id.clone(), hlc));
                    }
                }

                if attempt_tombstoned_keys.is_empty() {
                    {
                        let service = self.upgrade_service()?;
                        let svc = lock_service(&service);
                        let mut row = svc.storage().ensure_e2ee_sync_state()?;
                        row.config.categories.secrets = false;
                        if !(attempt == 0 && was_caught_up_at_start) {
                            row.last_remote_etag = None;
                            row.last_remote_updated_at = None;
                        }
                        svc.storage().save_e2ee_sync_state(&row)?;
                        svc.storage()
                            .clear_disabled_e2ee_dirty_records(&row.config.categories)?;
                    }
                    let status = self.status()?;
                    self.emit_status(status.clone(), 0, None);
                    return Ok(status);
                }

                let signed = finalize_document(
                    &dek,
                    doc.vault_id,
                    doc.tombstone_gc_watermark_hlc,
                    doc.created_at_ms.or(Some(now_ms)),
                    now_ms,
                    state_row.device_id.clone(),
                    E2eeDocumentSource::CloudSync,
                    doc.key_slots,
                    doc.records,
                    doc.inline_blobs,
                )?;
                let bytes =
                    serde_json::to_vec(&signed).map_err(|_| AppError::new(ErrorCode::Internal))?;
                let condition = match remote_raw.etag.as_deref() {
                    Some(tag) if last_conflict_etag.as_deref() == Some(tag) => {
                        PutCondition::Unconditional
                    }
                    Some(tag) => PutCondition::IfMatch(tag),
                    None => PutCondition::Unconditional,
                };
                match transport.put_document(bytes, condition).await {
                    Ok(put) => {
                        {
                            let service = self.upgrade_service()?;
                            let svc = lock_service(&service);
                            let mut row = svc.storage().ensure_e2ee_sync_state()?;
                            row.config.categories.secrets = false;
                            row.last_hlc = clock.encode();
                            if attempt == 0 && was_caught_up_at_start {
                                row.last_remote_etag = put.etag;
                                row.last_remote_updated_at = put.updated_at;
                            } else {
                                // Foreign records may have been present in the remote doc we
                                // modified; clear watermarks so the next sync pulls them.
                                row.last_remote_etag = None;
                                row.last_remote_updated_at = None;
                            }
                            row.config.last_remote_meta = Some(StoredRemoteMeta {
                                app_version: signed.app_version,
                                updated_by_device: Some(signed.updated_by_device),
                                updated_at_ms: Some(signed.updated_at_ms),
                            });
                            row.last_sync_at = Some(now_rfc3339());
                            svc.storage().save_e2ee_sync_state(&row)?;
                            for (key, kind, rec_id, hlc) in attempt_tombstoned_keys {
                                svc.storage().upsert_e2ee_sync_record(&E2eeSyncRecordRow {
                                    record_key: key,
                                    kind,
                                    record_id: rec_id,
                                    hlc,
                                    deleted: true,
                                    deleted_at_ms: Some(now_ms),
                                    dirty: false,
                                    payload_hash: None,
                                })?;
                            }
                            svc.storage()
                                .clear_disabled_e2ee_dirty_records(&row.config.categories)?;
                        }
                        let status = self.status()?;
                        self.emit_status(status.clone(), 0, None);
                        return Ok(status);
                    }
                    Err(SyncTransportError::Conflict) if attempt + 1 < MAX_CONFLICT_RETRIES => {
                        last_conflict_etag = remote_raw.etag;
                        continue;
                    }
                    Err(err) => return Err(self.map_transport_err(err)),
                }
            }
            Err(AppError::new(ErrorCode::SyncRemoteConflict))
        }
        .await;
        if let Err(ref err) = res {
            self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                backend: Some(backend_diag),
                operation: E2eeSyncOperation::ClearRemoteSecrets,
                code: err.code,
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }
        res
    }

    fn load_cached_dek(&self, vault_id: &str) -> Result<VaultDek, AppError> {
        let secret = self
            .secrets
            .get(&dek_secret_key(vault_id))?
            .ok_or_else(|| AppError::new(ErrorCode::SyncLocked))?;
        VaultDek::from_secret_string(secret.expose_secret())
            .map_err(|_| AppError::new(ErrorCode::SyncLocked))
    }

    async fn run_scheduled_sync(&self, kind: SyncRunKind) -> SyncRunOutcome {
        let ready = {
            let Some(service) = self.service.upgrade() else {
                return SyncRunOutcome::Skipped;
            };
            let svc = lock_service(&service);
            svc.storage()
                .load_e2ee_sync_state()
                .ok()
                .flatten()
                .is_some_and(|st| {
                    st.config.backend.is_some()
                        && st.config.auto_sync
                        && st
                            .vault_id
                            .as_deref()
                            .and_then(|vid| self.secrets.get(&dek_secret_key(vid)).ok().flatten())
                            .is_some()
                })
        };
        if !ready {
            return SyncRunOutcome::Skipped;
        }
        let force_full = kind != SyncRunKind::ForegroundProbe;
        let operation = if force_full {
            E2eeSyncOperation::ScheduledSync
        } else {
            E2eeSyncOperation::Probe
        };
        match self
            .run_sync_internal(force_full, E2eeMergeStrategy::Merge, false, operation)
            .await
        {
            Ok(()) => SyncRunOutcome::Succeeded,
            Err(err) => match err.code {
                ErrorCode::SyncAuthFailed
                | ErrorCode::SyncResourceNotFound
                | ErrorCode::SyncDirectoryMissing
                | ErrorCode::SyncLocked
                | ErrorCode::SyncPassphraseInvalid
                | ErrorCode::SyncVaultIncompatible
                | ErrorCode::SyncCorruptData
                | ErrorCode::SyncCertificate => SyncRunOutcome::FatalFailure,
                _ => {
                    let retry_after = if err.code == ErrorCode::SyncRateLimited {
                        self.runtime_status
                            .lock()
                            .ok()
                            .and_then(|mut rt| rt.last_rate_limit_retry_after.take())
                    } else {
                        None
                    };
                    SyncRunOutcome::TransientFailure { retry_after }
                }
            },
        }
    }

    async fn run_sync_internal(
        &self,
        force_pull: bool,
        strategy: E2eeMergeStrategy,
        initial_join: bool,
        operation: E2eeSyncOperation,
    ) -> Result<(), AppError> {
        let _guard = self.sync_lock.lock().await;
        Box::pin(self.run_sync_internal_locked(force_pull, strategy, initial_join, operation)).await
    }

    async fn run_sync_internal_locked(
        &self,
        force_pull: bool,
        strategy: E2eeMergeStrategy,
        initial_join: bool,
        operation: E2eeSyncOperation,
    ) -> Result<(), AppError> {
        let started = Instant::now();
        if let Ok(mut rt) = self.runtime_status.lock() {
            rt.last_rate_limit_retry_after = None;
        }
        let epoch_start = self.config_epoch.load(Ordering::SeqCst);
        let state_row = {
            let service = self.upgrade_service()?;
            let svc = lock_service(&service);
            svc.storage().ensure_e2ee_sync_state()?
        };
        let backend = state_row
            .config
            .backend
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::SyncNotConfigured))?;
        let backend_diag = diag_backend(&backend);
        let vault_id = state_row
            .vault_id
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::SyncLocked))?;
        let dek = self.load_cached_dek(&vault_id)?;
        // Replay any deferred child records whose local parent (remote folder
        // or OpenPGP secret key) has arrived, without forcing a full network
        // download when the remote ETag is otherwise unchanged.
        let _ = self.replay_pending_with_dek(&dek, &vault_id);
        let route = self.build_route(&state_row.config.route, None)?;
        let transport = match self
            .build_transport(&backend, &route, CredentialSource::Stored)
            .await
        {
            Ok(t) => t,
            Err(err) => {
                if self.config_epoch.load(Ordering::SeqCst) == epoch_start {
                    if let Ok(mut rt) = self.runtime_status.lock() {
                        rt.last_error = Some(err.clone());
                        rt.had_sync_failure = true;
                    }
                    self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                        backend: Some(backend_diag),
                        operation,
                        code: err.code,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    });
                }
                return Err(err);
            }
        };

        let had_prior_failure = state_row.last_error_code.is_some()
            || self
                .runtime_status
                .lock()
                .ok()
                .is_some_and(|rt| rt.had_sync_failure || rt.last_error.is_some());

        // Lightweight probe fast-path: if no local dirty changes and remote ETag/updated_at unchanged, skip download!
        if !force_pull {
            let dirty = {
                let service = self.upgrade_service()?;
                let svc = lock_service(&service);
                svc.storage().count_e2ee_dirty_records()?
            };
            if dirty == 0 {
                let probe = match transport
                    .probe_with_hint(state_row.last_remote_etag.as_deref())
                    .await
                    .map_err(|e| self.map_transport_err(e))
                {
                    Ok(p) => p,
                    Err(err) => {
                        if self.config_epoch.load(Ordering::SeqCst) == epoch_start {
                            if let Ok(mut rt) = self.runtime_status.lock() {
                                rt.last_error = Some(err.clone());
                                rt.had_sync_failure = true;
                            }
                            if let Ok(service) = self.upgrade_service() {
                                let svc = lock_service(&service);
                                if let Ok(mut row) = svc.storage().ensure_e2ee_sync_state() {
                                    row.last_error_code = Some(format!("{:?}", err.code));
                                    let _ = svc.storage().save_e2ee_sync_state(&row);
                                }
                            }
                            self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                                backend: Some(backend_diag),
                                operation: E2eeSyncOperation::Probe,
                                code: err.code,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                            });
                            if let Ok(st) = self.status() {
                                self.emit_status(st, 0, None);
                            }
                        }
                        return Err(err);
                    }
                };
                if self.config_epoch.load(Ordering::SeqCst) != epoch_start {
                    return Ok(());
                }
                let etag_same = probe.etag.is_some() && probe.etag == state_row.last_remote_etag;
                let updated_same = probe.etag.is_none()
                    && probe.updated_at.is_some()
                    && probe.updated_at == state_row.last_remote_updated_at
                    && (state_row.last_remote_etag.is_none()
                        || transport.probe_updated_at_is_strong_version());
                if probe.exists && (etag_same || updated_same) {
                    if had_prior_failure {
                        if let Ok(mut rt) = self.runtime_status.lock() {
                            rt.last_error = None;
                            rt.had_sync_failure = false;
                        }
                        if let Ok(service) = self.upgrade_service() {
                            let svc = lock_service(&service);
                            if let Ok(mut row) = svc.storage().ensure_e2ee_sync_state() {
                                row.last_error_code = None;
                                let _ = svc.storage().save_e2ee_sync_state(&row);
                            }
                        }
                        self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncRecovery {
                            backend: backend_diag,
                            operation: E2eeSyncOperation::Probe,
                            applied_records: 0,
                            elapsed_ms: started.elapsed().as_millis() as u64,
                        });
                        if let Ok(st) = self.status() {
                            self.emit_status(st, 0, None);
                        }
                    }
                    return Ok(());
                }
            }
        }

        // Mark syncing & emit event so the titlebar dynamic sync icon appears.
        // `syncing_guard` guarantees `rt.syncing` resets to `false` even if this future is
        // cancelled or timed out mid-flight (e.g. during `flush_on_exit`).
        if let Ok(mut rt) = self.runtime_status.lock() {
            rt.syncing = true;
            rt.last_error = None;
        }
        let syncing_guard = SyncingGuard(&self.runtime_status);
        if let Ok(st) = self.status() {
            self.emit_status(st, 0, None);
        }

        let result = Box::pin(self.execute_sync_loop(
            &*transport,
            &dek,
            &vault_id,
            strategy,
            initial_join,
            epoch_start,
        ))
        .await;

        let (applied_records, settings_revision, affected_accounts, offline_window_accounts) =
            match &result {
                Ok(tuple) => (tuple.0, tuple.1, tuple.2.clone(), tuple.3.clone()),
                Err(_) => (0, None, Vec::new(), Vec::new()),
            };

        drop(syncing_guard);
        if settings_revision.is_some() {
            (self.on_settings_reconcile)();
            self.rethread_notify.notify_one();
        }
        let config_changed = self.config_epoch.load(Ordering::SeqCst) != epoch_start;
        if !config_changed {
            match &result {
                Ok(_) => {
                    if let Ok(mut rt) = self.runtime_status.lock() {
                        rt.last_error = None;
                        rt.had_sync_failure = false;
                    }
                    if had_prior_failure {
                        self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncRecovery {
                            backend: backend_diag,
                            operation,
                            applied_records,
                            elapsed_ms: started.elapsed().as_millis() as u64,
                        });
                    }
                }
                Err(err) => {
                    if let Ok(mut rt) = self.runtime_status.lock() {
                        rt.last_error = Some(err.clone());
                        rt.had_sync_failure = true;
                    }
                    if let Ok(service) = self.upgrade_service() {
                        let svc = lock_service(&service);
                        if let Ok(mut row) = svc.storage().ensure_e2ee_sync_state() {
                            row.last_error_code = Some(format!("{:?}", err.code));
                            let _ = svc.storage().save_e2ee_sync_state(&row);
                        }
                    }
                    self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                        backend: Some(backend_diag),
                        operation,
                        code: err.code,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    });
                }
            }

            if !affected_accounts.is_empty() || !offline_window_accounts.is_empty() {
                (self.on_accounts_reconcile)(&affected_accounts, &offline_window_accounts);
            }

            if let Ok(st) = self.status() {
                self.emit_status(st, applied_records, settings_revision);
            }
        }

        result.map(|_| ())
    }

    async fn execute_sync_loop(
        &self,
        transport: &dyn SyncTransport,
        dek: &VaultDek,
        vault_id: &str,
        strategy: E2eeMergeStrategy,
        initial_join: bool,
        epoch_start: u64,
    ) -> Result<SyncApplyResult, AppError> {
        let mut total_applied = 0u32;
        let mut last_settings_rev = None;
        let mut all_affected_accounts = Vec::new();
        let mut all_offline_window_accounts = Vec::new();
        let mut last_conflict_etag: Option<String> = None;

        for attempt in 0..MAX_CONFLICT_RETRIES {
            if self.config_epoch.load(Ordering::SeqCst) != epoch_start {
                return Err(AppError::new(ErrorCode::SyncLocked));
            }
            let mut state_row = {
                let service = self.upgrade_service()?;
                let svc = lock_service(&service);
                svc.storage().ensure_e2ee_sync_state()?
            };
            let remote_raw = transport
                .fetch_document()
                .await
                .map_err(|e| self.map_transport_err(e))?;
            if self.config_epoch.load(Ordering::SeqCst) != epoch_start {
                return Err(AppError::new(ErrorCode::SyncLocked));
            }

            let (remote_doc, remote_etag, remote_updated_at) = match remote_raw {
                Some(raw) => {
                    let doc = parse_remote_document(&raw.bytes)?;
                    validate_remote_document(&doc, dek)?;
                    (Some(doc), raw.etag, raw.updated_at)
                }
                None => (None, None, None),
            };

            // Reconcile local<->vault account UUID aliases when two devices independently
            // added the same `(email, backend, host)` before syncing, so local SQLite keeps
            // its existing account UUID (preserving cached mail/folders) while the vault
            // maintains one canonical account record without duplicating or ping-ponging.
            if let Some(remote) = remote_doc.as_ref() {
                self.reconcile_remote_account_aliases(&mut state_row, remote, dek, vault_id);
            }

            let now_ms = now_utc_ms();
            let settings = self.settings_store();
            let remote_profiles = remote_doc
                .as_ref()
                .and_then(|doc| doc.records.get(record_kinds::PROFILES_KEY));
            let remote_account_groups = remote_doc
                .as_ref()
                .and_then(|doc| doc.records.get(record_kinds::ACCOUNT_GROUPS_KEY));
            let (mut collected, local_passthrough) =
                {
                    let service = self.upgrade_service()?;
                    let svc = lock_service(&service);
                    let c = collect_local_records(
                        &svc,
                        &settings,
                        &*self.secrets,
                        dek,
                        vault_id,
                        &state_row.config.categories,
                        &state_row.config.account_id_aliases,
                        now_ms,
                        ProfileTransfer::Cloud(remote_doc.as_ref().map(|doc| &doc.records)),
                    )?;
                    let mut pt = svc.storage().list_e2ee_passthrough()?;
                    if state_row.config.categories.preferences {
                        if pt.get(record_kinds::PROFILES_KEY).is_some_and(|env| {
                            env.schema_version <= collector::CURRENT_SCHEMA_VERSION
                        }) {
                            pt.remove(record_kinds::PROFILES_KEY);
                        }
                        if pt.get(record_kinds::ACCOUNT_GROUPS_KEY).is_some_and(|env| {
                            env.schema_version <= collector::CURRENT_SCHEMA_VERSION
                        }) {
                            pt.remove(record_kinds::ACCOUNT_GROUPS_KEY);
                        }
                    }
                    (c, pt)
                };

            let untracked_offline_keys: std::collections::HashSet<String> = if initial_join {
                std::collections::HashSet::new()
            } else {
                collected
                    .untracked_keys
                    .iter()
                    .filter(|k| *k == "pref_offline:singleton" || k.starts_with("account_offline:"))
                    .cloned()
                    .collect()
            };
            let untracked_for_merge = if initial_join {
                Some(&collected.untracked_keys)
            } else if !untracked_offline_keys.is_empty() {
                Some(&untracked_offline_keys)
            } else {
                None
            };

            let (mut merge_out, mut next_hlc) = merge_records(
                &collected.records,
                &local_passthrough,
                remote_doc.as_ref(),
                &state_row.config.categories,
                strategy,
                now_ms,
                &collected.updated_hlc,
                &state_row.device_id,
                untracked_for_merge,
            );

            // A previously unavailable mailbox may have arrived even if the
            // canonical profile record itself did not change.
            if strategy == E2eeMergeStrategy::Merge
                && let Some(remote) = remote_profiles
                && collected.records.get(record_kinds::PROFILES_KEY) == Some(remote)
            {
                merge_out
                    .remote_winners
                    .push((record_kinds::PROFILES_KEY.to_owned(), remote.clone()));
            }
            // Same hydration rule for account groups carrying previously unavailable accounts.
            if strategy == E2eeMergeStrategy::Merge
                && let Some(remote) = remote_account_groups
                && collected.records.get(record_kinds::ACCOUNT_GROUPS_KEY) == Some(remote)
            {
                merge_out
                    .remote_winners
                    .push((record_kinds::ACCOUNT_GROUPS_KEY.to_owned(), remote.clone()));
            }

            // Under `PreferLocal`, ensure other devices actually converge to local
            // state by advancing HLCs past remote records and tombstoning enabled
            // remote-only records.
            if strategy == E2eeMergeStrategy::PreferLocal
                && let Some(remote) = remote_doc.as_ref()
            {
                let mut re_stamped = false;
                for (key, remote_env) in &remote.records {
                    if !record_kinds::is_known(&remote_env.kind)
                        || remote_env.schema_version > collector::CURRENT_SCHEMA_VERSION
                        || !record_kinds::enabled_by(&remote_env.kind, &state_row.config.categories)
                    {
                        continue;
                    }
                    if let Some(local_env) = merge_out.merged_records.get_mut(key) {
                        if merge::compare_hlc(&local_env.hlc, &remote_env.hlc).is_le()
                            && let Ok(plain) = crypto::decrypt_record(
                                dek,
                                vault_id,
                                key,
                                &local_env.kind,
                                &local_env.id,
                                &local_env.hlc,
                                local_env.deleted,
                                local_env.schema_version,
                                &local_env.nonce_b64,
                                &local_env.ciphertext_b64,
                            )
                        {
                            next_hlc = HlcTimestamp::tick(&next_hlc, now_ms, &state_row.device_id);
                            let hlc = next_hlc.encode();
                            let (nonce_b64, ciphertext_b64) = crypto::encrypt_record(
                                dek,
                                vault_id,
                                key,
                                &local_env.kind,
                                &local_env.id,
                                &hlc,
                                local_env.deleted,
                                local_env.schema_version,
                                &plain,
                            )
                            .map_err(|_| AppError::new(ErrorCode::Internal))?;
                            local_env.hlc = hlc;
                            local_env.nonce_b64 = nonce_b64;
                            local_env.ciphertext_b64 = ciphertext_b64;
                            re_stamped = true;
                        }
                    } else if !remote_env.deleted {
                        next_hlc = HlcTimestamp::tick(&next_hlc, now_ms, &state_row.device_id);
                        let hlc = next_hlc.encode();
                        let (nonce_b64, ciphertext_b64) = crypto::encrypt_record(
                            dek,
                            vault_id,
                            key,
                            &remote_env.kind,
                            &remote_env.id,
                            &hlc,
                            true,
                            remote_env.schema_version,
                            b"",
                        )
                        .map_err(|_| AppError::new(ErrorCode::Internal))?;
                        merge_out.merged_records.insert(
                            key.clone(),
                            model::SyncRecordEnvelope {
                                kind: remote_env.kind.clone(),
                                id: remote_env.id.clone(),
                                schema_version: remote_env.schema_version,
                                hlc,
                                deleted: true,
                                deleted_at_ms: Some(now_ms),
                                nonce_b64,
                                ciphertext_b64,
                            },
                        );
                        re_stamped = true;
                    }
                }
                if re_stamped {
                    merge_out.needs_push = true;
                }
            }

            // Download any blobs needed by winning remote signature/template records.
            let mut decrypted_blobs = BTreeMap::new();
            if let Some(remote) = remote_doc.as_ref() {
                for (blob_id, inline) in &remote.inline_blobs {
                    if let Ok(enc) = B64.decode(&inline.data_b64)
                        && let Ok(plain) = decrypt_blob(dek, vault_id, blob_id, &enc)
                    {
                        decrypted_blobs.insert(blob_id.clone(), plain);
                    }
                }
            }
            if transport.supports_external_blobs() {
                // Pre-fetch blobs referenced by remote signature/template winners not yet in local BlobStore.
                let needed_hashes =
                    self.collect_needed_blob_hashes(dek, vault_id, &merge_out.remote_winners);
                for blob_id in needed_hashes {
                    if decrypted_blobs.contains_key(&blob_id) {
                        continue;
                    }
                    if let Ok(Some(enc)) = transport.get_blob(&blob_id).await
                        && let Ok(plain) = decrypt_blob(dek, vault_id, &blob_id, &enc)
                    {
                        decrypted_blobs.insert(blob_id, plain);
                    }
                }
            }
            if self.config_epoch.load(Ordering::SeqCst) != epoch_start {
                return Err(AppError::new(ErrorCode::SyncLocked));
            }

            // Apply winning remote records locally (`RemoteApply`, dirty = 0),
            // and replay any deferred `e2ee_sync_pending` records whose parent
            // arrived since the last round.
            let mut applied_keys = std::collections::HashSet::new();
            let mut recollect_needed = false;
            let has_pending = {
                let service = self.upgrade_service()?;
                let svc = lock_service(&service);
                !svc.storage().list_e2ee_pending()?.is_empty()
            };
            if !merge_out.remote_winners.is_empty() || has_pending {
                let remote_has_pref_offline = remote_doc.as_ref().is_some_and(|doc| {
                    doc.records
                        .get("pref_offline:singleton")
                        .is_some_and(|env| !env.deleted)
                });
                let service = self.upgrade_service()?;
                let mut svc = lock_service(&service);
                let report = apply_remote_winners(
                    &mut svc,
                    &settings,
                    &*self.secrets,
                    dek,
                    vault_id,
                    &merge_out.remote_winners,
                    &decrypted_blobs,
                    &state_row.config.categories,
                    &state_row.config.account_id_aliases,
                    ProfileTransfer::Cloud(Some(&merge_out.merged_records)),
                    remote_has_pref_offline,
                )?;
                total_applied = total_applied.saturating_add(report.applied_records);
                if report.settings_revision.is_some() {
                    last_settings_rev = report.settings_revision;
                }
                all_affected_accounts.extend(report.affected_account_ids);
                all_offline_window_accounts.extend(report.offline_window_account_ids);
                applied_keys = report.applied_keys;
                recollect_needed = report.recollect_needed;
            }

            // If natural-key merging modified a winning contact/group or retired a
            // superseded duplicate ID, re-collect and re-merge against the remote
            // document so the pushed snapshot carries the merged fields and tombstones.
            if recollect_needed {
                let service = self.upgrade_service()?;
                let svc = lock_service(&service);
                collected = collect_local_records(
                    &svc,
                    &settings,
                    &*self.secrets,
                    dek,
                    vault_id,
                    &state_row.config.categories,
                    &state_row.config.account_id_aliases,
                    now_ms,
                    ProfileTransfer::Cloud(remote_doc.as_ref().map(|doc| &doc.records)),
                )?;
                let (re_merged, re_hlc) = merge_records(
                    &collected.records,
                    &local_passthrough,
                    remote_doc.as_ref(),
                    &state_row.config.categories,
                    strategy,
                    now_ms,
                    &collected.updated_hlc,
                    &state_row.device_id,
                    None,
                );
                merge_out.merged_records = re_merged.merged_records;
                merge_out.needs_push |= re_merged.needs_push;
                merge_out.next_gc_watermark_hlc = re_merged.next_gc_watermark_hlc;
                next_hlc = re_hlc;
                // Ensure the newly merged winner & tombstones are updated in
                // `e2ee_sync_records` on push/settle rather than skipped.
                for key in collected.records.keys() {
                    if let Some(env) = merge_out.merged_records.get(key)
                        && (env.kind == record_kinds::CONTACT
                            || env.kind == record_kinds::CONTACT_GROUP
                            || env.kind == record_kinds::PREF_OFFLINE
                            || env.kind == record_kinds::PREF_MAIL)
                    {
                        applied_keys.remove(key);
                    }
                }
            }

            // Save passthrough records for forward compatibility.
            {
                let service = self.upgrade_service()?;
                let svc = lock_service(&service);
                svc.storage()
                    .replace_e2ee_passthrough(&merge_out.passthrough_records)?;
            }

            // Push back if merged state differs from remote.
            if merge_out.needs_push {
                // Never push a vault with zero `key_slots` (e.g. if the remote file was
                // deleted externally): lock this device cleanly so the user re-initializes
                // with their passphrase instead of bricking the remote vault.
                let Some(key_slots) = remote_doc
                    .as_ref()
                    .map(|d| d.key_slots.clone())
                    .filter(|slots| !slots.is_empty())
                else {
                    let _ = self.secrets.delete(&dek_secret_key(vault_id));
                    let service = self.upgrade_service()?;
                    let svc = lock_service(&service);
                    let mut row = svc.storage().ensure_e2ee_sync_state()?;
                    row.vault_id = None;
                    row.config.profiles_projection = None;
                    row.config.account_groups_projection = None;
                    row.last_remote_etag = None;
                    row.last_remote_updated_at = None;
                    row.last_synced_hlc = None;
                    svc.storage().reset_e2ee_vault_tracking()?;
                    svc.storage().save_e2ee_sync_state(&row)?;
                    return Err(AppError::new(ErrorCode::SyncLocked));
                };
                let (mut inline_blobs, skipped_count) = self
                    .upload_blobs_for_transport(transport, dek, vault_id, &collected.blobs)
                    .await?;
                if self.config_epoch.load(Ordering::SeqCst) != epoch_start {
                    return Err(AppError::new(ErrorCode::SyncLocked));
                }
                if let Some(remote) = remote_doc.as_ref() {
                    for (k, v) in &remote.inline_blobs {
                        inline_blobs.entry(k.clone()).or_insert_with(|| v.clone());
                    }
                }
                let next_doc = finalize_document(
                    dek,
                    vault_id.to_owned(),
                    merge_out.next_gc_watermark_hlc.clone(),
                    remote_doc
                        .as_ref()
                        .and_then(|d| d.created_at_ms)
                        .or(Some(now_ms)),
                    now_ms,
                    state_row.device_id.clone(),
                    E2eeDocumentSource::CloudSync,
                    key_slots,
                    merge_out.merged_records.clone(),
                    inline_blobs,
                )?;
                let doc_bytes = serde_json::to_vec(&next_doc)
                    .map_err(|_| AppError::new(ErrorCode::Internal))?;
                let condition = if remote_doc.is_none() {
                    PutCondition::CreateNew
                } else if let Some(tag) = remote_etag.as_deref() {
                    if last_conflict_etag.as_deref() == Some(tag) {
                        // Escape stuck WebDAV/S3 conditional proxies that reject matching ETags
                        // with 412 yet immediately return the identical ETag on re-fetch.
                        PutCondition::Unconditional
                    } else {
                        PutCondition::IfMatch(tag)
                    }
                } else {
                    PutCondition::Unconditional
                };
                match transport.put_document(doc_bytes, condition).await {
                    Ok(put_outcome) => {
                        if self.config_epoch.load(Ordering::SeqCst) != epoch_start {
                            return Err(AppError::new(ErrorCode::SyncLocked));
                        }
                        self.record_push_success(
                            &merge_out.merged_records,
                            &collected.payload_hashes,
                            &applied_keys,
                            &next_hlc,
                            put_outcome,
                            skipped_count,
                            StoredRemoteMeta {
                                app_version: next_doc.app_version,
                                updated_by_device: Some(next_doc.updated_by_device),
                                updated_at_ms: Some(next_doc.updated_at_ms),
                            },
                        )?;
                        return Ok((
                            total_applied,
                            last_settings_rev,
                            all_affected_accounts,
                            all_offline_window_accounts,
                        ));
                    }
                    Err(SyncTransportError::Conflict) if attempt + 1 < MAX_CONFLICT_RETRIES => {
                        last_conflict_etag = remote_etag;
                        continue;
                    }
                    Err(err) => return Err(self.map_transport_err(err)),
                }
            } else {
                if self.config_epoch.load(Ordering::SeqCst) != epoch_start {
                    return Err(AppError::new(ErrorCode::SyncLocked));
                }
                // No push needed; update local watermarks & clear dirty flags.
                let service = self.upgrade_service()?;
                let svc = lock_service(&service);
                let mut row = svc.storage().ensure_e2ee_sync_state()?;
                row.last_hlc = next_hlc.encode();
                row.last_synced_hlc = Some(next_hlc.encode());
                if let Some(etag) = remote_etag {
                    row.last_remote_etag = Some(etag);
                }
                if let Some(updated_at) = remote_updated_at {
                    row.last_remote_updated_at = Some(updated_at);
                }
                if let Some(remote) = remote_doc.as_ref() {
                    row.config.last_remote_meta = Some(StoredRemoteMeta {
                        app_version: remote.app_version.clone(),
                        updated_by_device: Some(remote.updated_by_device.clone()),
                        updated_at_ms: Some(remote.updated_at_ms),
                    });
                }
                row.last_sync_at = Some(now_rfc3339());
                row.last_error_code = None;
                svc.storage().save_e2ee_sync_state(&row)?;
                let pending_keys: std::collections::HashSet<String> = svc
                    .storage()
                    .list_e2ee_pending()?
                    .into_iter()
                    .map(|(k, _)| k)
                    .collect();
                for (key, env) in &collected.records {
                    if applied_keys.contains(key) || pending_keys.contains(key) {
                        continue;
                    }
                    svc.storage().upsert_e2ee_sync_record(&E2eeSyncRecordRow {
                        record_key: key.clone(),
                        kind: env.kind.clone(),
                        record_id: env.id.clone(),
                        hlc: env.hlc.clone(),
                        deleted: env.deleted,
                        deleted_at_ms: env.deleted_at_ms,
                        dirty: false,
                        payload_hash: collected.payload_hashes.get(key).cloned(),
                    })?;
                }
                return Ok((
                    total_applied,
                    last_settings_rev,
                    all_affected_accounts,
                    all_offline_window_accounts,
                ));
            }
        }
        Err(AppError::new(ErrorCode::SyncRemoteConflict))
    }

    fn reconcile_remote_account_aliases(
        &self,
        state_row: &mut crate::storage::e2ee_sync::E2eeSyncStateRow,
        remote: &SyncDocument,
        dek: &VaultDek,
        vault_id: &str,
    ) {
        let Some(service) = self.service.upgrade() else {
            return;
        };
        let svc = lock_service(&service);
        let Ok(local_accounts) = svc.storage().export_synced_accounts() else {
            return;
        };
        let local_ids: std::collections::HashSet<String> =
            local_accounts.iter().map(|(a, _)| a.id.clone()).collect();
        let mut aliases_changed = false;
        let before_len = state_row.config.account_id_aliases.len();
        state_row
            .config
            .account_id_aliases
            .retain(|local_id, _| local_ids.contains(local_id));
        if state_row.config.account_id_aliases.len() != before_len {
            aliases_changed = true;
        }
        let active_vault_ids: std::collections::HashSet<&str> = state_row
            .config
            .account_id_aliases
            .values()
            .map(String::as_str)
            .collect();
        let before_pending = state_row.config.pending_rebound_accounts.len();
        state_row
            .config
            .pending_rebound_accounts
            .retain(|vault_id| active_vault_ids.contains(vault_id.as_str()));
        if state_row.config.pending_rebound_accounts.len() != before_pending {
            aliases_changed = true;
        }

        // Only consider unambiguous (1:1) local dedup keys so multiple accounts sharing
        // the same `(email, backend, host)` are never aliased to the wrong vault UUID.
        let mut local_dedup_groups: std::collections::HashMap<_, Vec<String>> =
            std::collections::HashMap::new();
        for (a, _) in &local_accounts {
            local_dedup_groups
                .entry(crate::storage::e2ee_sync::account_dedup_key(a))
                .or_default()
                .push(a.id.clone());
        }
        let local_by_dedup: std::collections::HashMap<_, String> = local_dedup_groups
            .into_iter()
            .filter_map(|(k, mut ids)| {
                if ids.len() == 1 {
                    Some((k, ids.remove(0)))
                } else {
                    None
                }
            })
            .collect();

        // Likewise group live remote accounts by dedup key and only bind unambiguous ones.
        let mut remote_dedup_groups: std::collections::HashMap<_, Vec<String>> =
            std::collections::HashMap::new();
        for (key, env) in &remote.records {
            if env.kind != record_kinds::ACCOUNT || env.deleted {
                continue;
            }
            if let Ok(plain) = crypto::decrypt_record(
                dek,
                vault_id,
                key,
                &env.kind,
                &env.id,
                &env.hlc,
                env.deleted,
                env.schema_version,
                &env.nonce_b64,
                &env.ciphertext_b64,
            ) && let Ok(acct) =
                serde_json::from_slice::<crate::storage::e2ee_sync::SyncedAccountPayload>(&plain)
            {
                remote_dedup_groups
                    .entry(crate::storage::e2ee_sync::account_dedup_key(&acct))
                    .or_default()
                    .push(acct.id);
            }
        }

        let existing_records: std::collections::HashMap<String, E2eeSyncRecordRow> = svc
            .storage()
            .list_e2ee_sync_records()
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r.record_key.clone(), r))
            .collect();

        for (dedup_key, mut remote_ids) in remote_dedup_groups {
            if remote_ids.len() != 1 {
                continue;
            }
            let remote_id = remote_ids.remove(0);
            let Some(local_id) = local_by_dedup.get(&dedup_key) else {
                continue;
            };
            if local_id == &remote_id || local_ids.contains(&remote_id) {
                continue;
            }
            if state_row
                .config
                .account_id_aliases
                .values()
                .any(|v| v == &remote_id)
            {
                continue;
            }
            match state_row.config.account_id_aliases.get(local_id).cloned() {
                None => {
                    state_row
                        .config
                        .account_id_aliases
                        .insert(local_id.clone(), remote_id);
                    aliases_changed = true;
                }
                Some(existing_vault_id) => {
                    // If the previously aliased vault account was deleted remotely and the
                    // user later re-added the same mailbox with a new vault UUID, rebind
                    // cleanly to the new live remote UUID instead of creating a duplicate.
                    let existing_key = format!("{}:{existing_vault_id}", record_kinds::ACCOUNT);
                    let existing_is_live = remote
                        .records
                        .get(&existing_key)
                        .is_some_and(|env| !env.deleted);
                    if !existing_is_live {
                        // Preserve suppression of stale local account `local_id` across the
                        // rebind (`V1 -> V2`) via local-only `pending_rebound_accounts` so
                        // `collect_local_records` does not mint a newer local HLC that
                        // clobbers the newly re-added remote `V2` (and never publishes a
                        // phantom `account:{local_id}` tombstone to the remote vault).
                        let prior_tombstoned = existing_records
                            .get(&existing_key)
                            .is_some_and(|r| r.deleted && !r.dirty)
                            || remote
                                .records
                                .get(&existing_key)
                                .is_some_and(|env| env.deleted);
                        let local_key = format!("{}:{local_id}", record_kinds::ACCOUNT);
                        let local_dirty_live = existing_records
                            .get(&local_key)
                            .is_some_and(|r| r.dirty && !r.deleted)
                            || existing_records
                                .get(&existing_key)
                                .is_some_and(|r| r.dirty && !r.deleted);
                        if prior_tombstoned && !local_dirty_live {
                            state_row
                                .config
                                .pending_rebound_accounts
                                .insert(remote_id.clone());
                        }
                        state_row
                            .config
                            .account_id_aliases
                            .insert(local_id.clone(), remote_id);
                        aliases_changed = true;
                    }
                }
            }
        }
        if aliases_changed && let Ok(mut latest) = svc.storage().ensure_e2ee_sync_state() {
            latest.config.account_id_aliases = state_row.config.account_id_aliases.clone();
            latest.config.pending_rebound_accounts =
                state_row.config.pending_rebound_accounts.clone();
            let _ = svc.storage().save_e2ee_sync_state(&latest);
        }
    }

    fn collect_needed_blob_hashes(
        &self,
        dek: &VaultDek,
        vault_id: &str,
        winners: &[(String, model::SyncRecordEnvelope)],
    ) -> Vec<String> {
        let mut hashes = Vec::new();
        for (key, env) in winners {
            if env.deleted {
                continue;
            }
            if env.kind != record_kinds::SIGNATURE
                && env.kind != record_kinds::TEMPLATE
                && env.kind != record_kinds::ACCOUNT
            {
                continue;
            }
            if let Ok(plain) = crypto::decrypt_record(
                dek,
                vault_id,
                key,
                &env.kind,
                &env.id,
                &env.hlc,
                env.deleted,
                env.schema_version,
                &env.nonce_b64,
                &env.ciphertext_b64,
            ) {
                if env.kind == record_kinds::ACCOUNT
                    && let Ok(acct) = serde_json::from_slice::<
                        crate::storage::e2ee_sync::SyncedAccountPayload,
                    >(&plain)
                {
                    if let Some(crate::accounts::types::AccountIcon::Custom { hash, .. }) =
                        acct.icon
                    {
                        hashes.push(hash);
                    }
                } else if env.kind == record_kinds::SIGNATURE
                    && let Ok(sig) = serde_json::from_slice::<
                        crate::storage::e2ee_sync::SyncedSignaturePayload,
                    >(&plain)
                {
                    for img in sig.images {
                        hashes.push(img.blob_hash);
                    }
                } else if env.kind == record_kinds::TEMPLATE
                    && let Ok(tmpl) = serde_json::from_slice::<
                        crate::storage::e2ee_sync::SyncedTemplatePayload,
                    >(&plain)
                {
                    for f in tmpl.files {
                        hashes.push(f.blob_hash);
                    }
                }
            }
        }
        hashes
    }

    async fn upload_blobs_for_transport(
        &self,
        transport: &dyn SyncTransport,
        dek: &VaultDek,
        vault_id: &str,
        blobs: &BTreeMap<String, Vec<u8>>,
    ) -> Result<(BTreeMap<String, InlineBlob>, u32), AppError> {
        let mut inline_blobs = BTreeMap::new();
        let mut skipped = 0u32;

        if transport.supports_external_blobs() {
            for (blob_id, raw) in blobs {
                let already_present = {
                    let service = self.upgrade_service()?;
                    let svc = lock_service(&service);
                    svc.storage()
                        .is_e2ee_blob_remote_present(blob_id)
                        .unwrap_or(false)
                };
                if already_present {
                    continue;
                }
                let encrypted = encrypt_blob(dek, vault_id, blob_id, raw)
                    .map_err(|_| AppError::new(ErrorCode::Internal))?;
                transport
                    .put_blob(blob_id, encrypted)
                    .await
                    .map_err(|e| self.map_transport_err(e))?;
                let service = self.upgrade_service()?;
                let svc = lock_service(&service);
                let _ = svc
                    .storage()
                    .mark_e2ee_blob_remote_present(blob_id, blob_id);
            }
        } else {
            // GitHub Gist / Gitee: enforce inline blob size caps and skip oversized attachments gracefully.
            let mut total_inline = 0usize;
            for (blob_id, raw) in blobs {
                if raw.len() > GIST_MAX_INLINE_BLOB_BYTES
                    || total_inline.saturating_add(raw.len()) > GIST_MAX_TOTAL_INLINE_BYTES
                {
                    skipped = skipped.saturating_add(1);
                    continue;
                }
                let encrypted = encrypt_blob(dek, vault_id, blob_id, raw)
                    .map_err(|_| AppError::new(ErrorCode::Internal))?;
                inline_blobs.insert(
                    blob_id.clone(),
                    InlineBlob {
                        data_b64: B64.encode(encrypted),
                    },
                );
                total_inline = total_inline.saturating_add(raw.len());
            }
        }
        Ok((inline_blobs, skipped))
    }

    #[allow(clippy::too_many_arguments)]
    fn record_push_success(
        &self,
        merged: &BTreeMap<String, model::SyncRecordEnvelope>,
        payload_hashes: &std::collections::HashMap<String, String>,
        applied_keys: &std::collections::HashSet<String>,
        next_hlc: &HlcTimestamp,
        put_outcome: transport::PutOutcome,
        skipped_attachments_count: u32,
        remote_meta: StoredRemoteMeta,
    ) -> Result<(), AppError> {
        let service = self.upgrade_service()?;
        let svc = lock_service(&service);
        let mut row = svc.storage().ensure_e2ee_sync_state()?;
        row.last_hlc = next_hlc.encode();
        row.last_synced_hlc = Some(next_hlc.encode());
        row.last_remote_etag = put_outcome.etag;
        row.last_remote_updated_at = put_outcome.updated_at;
        row.config.last_remote_meta = Some(remote_meta);
        if let Some(created_id) = put_outcome.created_gist_id {
            match &mut row.config.backend {
                Some(StoredBackendConfig::GithubGist { gist_id, .. })
                | Some(StoredBackendConfig::Gitee { gist_id, .. }) => {
                    if gist_id.is_empty() {
                        *gist_id = created_id;
                    }
                }
                _ => {}
            }
        }
        row.last_sync_at = Some(now_rfc3339());
        row.last_error_code = None;
        row.skipped_attachments_count = skipped_attachments_count;
        svc.storage().save_e2ee_sync_state(&row)?;

        let pending_keys: std::collections::HashSet<String> = svc
            .storage()
            .list_e2ee_pending()?
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        for (key, env) in merged {
            if record_kinds::is_known(&env.kind)
                && env.schema_version <= collector::CURRENT_SCHEMA_VERSION
                && record_kinds::enabled_by(&env.kind, &row.config.categories)
                && !applied_keys.contains(key)
                && !pending_keys.contains(key)
            {
                svc.storage().upsert_e2ee_sync_record(&E2eeSyncRecordRow {
                    record_key: key.clone(),
                    kind: env.kind.clone(),
                    record_id: env.id.clone(),
                    hlc: env.hlc.clone(),
                    deleted: env.deleted,
                    deleted_at_ms: env.deleted_at_ms,
                    dirty: false,
                    payload_hash: payload_hashes.get(key).cloned(),
                })?;
            }
        }
        // Clean up local tracking rows for enabled categories that were GC-purged from `merged`.
        for existing in svc.storage().list_e2ee_sync_records()? {
            if record_kinds::enabled_by(&existing.kind, &row.config.categories)
                && !merged.contains_key(&existing.record_key)
                && !pending_keys.contains(&existing.record_key)
            {
                svc.storage()
                    .delete_e2ee_sync_record(&existing.record_key)?;
            }
        }
        Ok(())
    }

    // --- Offline `.mailxbak` backup operations ---

    pub fn export_backup(
        &self,
        passphrase: &SecretValue,
        include_secrets: bool,
    ) -> Result<Vec<u8>, AppError> {
        let service = self.upgrade_service()?;
        let svc = lock_service(&service);
        let settings = self.settings_store();
        export_backup_bytes(
            &svc,
            &settings,
            &*self.secrets,
            passphrase.expose_secret(),
            include_secrets,
            E2eeDocumentSource::ManualBackup,
            None,
        )
    }

    pub fn preview_backup(
        &self,
        bytes: &[u8],
        passphrase: Option<&SecretValue>,
        recovery_key: Option<&SecretValue>,
    ) -> Result<model::E2eeMergePreview, AppError> {
        let (unlock, _) = backup_unlock(passphrase, recovery_key)?;
        let service = self.upgrade_service()?;
        let svc = lock_service(&service);
        preview_backup_bytes(&svc, bytes, unlock)
    }

    pub fn import_backup(
        &self,
        bytes: &[u8],
        passphrase: Option<&SecretValue>,
        recovery_key: Option<&SecretValue>,
        strategy: E2eeMergeStrategy,
    ) -> Result<E2eeBackupImportOutcome, AppError> {
        let started = Instant::now();
        let res: Result<E2eeBackupImportOutcome, AppError> = (|| {
            let (unlock, snapshot_passphrase) = backup_unlock(passphrase, recovery_key)?;
            let settings = self.settings_store();
            let (outcome, settings_rev, affected, offline_only) = {
                let service = self.upgrade_service()?;
                let mut svc = lock_service(&service);
                import_backup_bytes(
                    &mut svc,
                    &settings,
                    &*self.secrets,
                    &self.data_dir,
                    bytes,
                    unlock,
                    &snapshot_passphrase,
                    strategy,
                )?
            };
            if !affected.is_empty() || !offline_only.is_empty() {
                (self.on_accounts_reconcile)(&affected, &offline_only);
            }
            if settings_rev.is_some() {
                (self.on_settings_reconcile)();
                self.rethread_notify.notify_one();
            }
            if let Ok(st) = self.status() {
                self.emit_status(st, outcome.applied_records, settings_rev);
            }
            Ok(outcome)
        })();
        if let Err(ref err) = res {
            self.emit_sync_diagnostic(DiagnosticEvent::E2eeSyncFailure {
                backend: None,
                operation: E2eeSyncOperation::BackupImport,
                code: err.code,
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }
        res
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::accounts::types::*;
    use crate::secrets::test_support::MemorySecrets;
    use crate::settings::{MailProfile, ProfilesSettingsPatch, SettingsPatch};
    use tempfile::TempDir;

    static GIST_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn make_imap_account_request(email: &str, tls: TlsMode) -> CreateAccountRequest {
        CreateAccountRequest {
            request_id: Uuid::new_v4().to_string(),
            config: AccountConfigInput {
                display_name: format!("Acct {email}"),
                color: Some("#2563eb".into()),
                sender_name: Some("Alice".into()),
                use_provider_icon: true,
                sync_window: None,
                sync_interval: None,
                offline_window: None,
                email_address: email.into(),
                provider_id: None,
                connection: MailConnection::ImapSmtp {
                    imap: ConnectionConfig {
                        host: "imap.example.test".into(),
                        port: 993,
                        tls,
                        username: email.into(),
                        trusted_certificate: None,
                    },
                    smtp: ConnectionConfig {
                        host: "smtp.example.test".into(),
                        port: 465,
                        tls,
                        username: email.into(),
                        trusted_certificate: None,
                    },
                },
                authentication: AuthenticationInput::Password {
                    credentials: PasswordAuthenticationInput::Shared {
                        password: SecretUpdate::Replace {
                            value: SecretValue::new("super-secret-pw".into()),
                        },
                    },
                },
                route: RouteInput::Direct,
            },
        }
    }

    #[test]
    fn cloud_profiles_remap_accounts_keep_local_selection_and_recover_missing_memberships() {
        let source_dir = TempDir::new().unwrap();
        let source_secrets = Arc::new(MemorySecrets::default());
        let mut source = AccountService::open(source_dir.path(), source_secrets.clone()).unwrap();
        let source_settings = SettingsStore::open(source_dir.path()).unwrap();
        let shared = source
            .create(make_imap_account_request(
                "work@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let missing = source
            .create(make_imap_account_request(
                "other@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let shared_id = Uuid::parse_str(&shared.id).unwrap();
        let missing_id = Uuid::parse_str(&missing.id).unwrap();
        let work_id = Uuid::new_v4();
        let personal_id = Uuid::new_v4();
        let work = MailProfile {
            id: work_id,
            name: "Work".into(),
            color: "#2563eb".into(),
            account_ids: vec![shared_id, missing_id],
            default_sender_account_id: Some(missing_id),
        };
        let personal = MailProfile {
            id: personal_id,
            name: "Personal".into(),
            account_ids: vec![shared_id],
            default_sender_account_id: None,
            ..work.clone()
        };
        let slots = vec![Some(personal_id), None, Some(work_id)];
        source_settings
            .patch(SettingsPatch {
                profiles: Some(ProfilesSettingsPatch {
                    profiles: Some(vec![work, personal.clone()]),
                    shortcut_slots: Some(slots.clone()),
                    active_profile_id: Some(Some(work_id)),
                }),
                ..Default::default()
            })
            .unwrap();

        let receiver_dir = TempDir::new().unwrap();
        let receiver_secrets = Arc::new(MemorySecrets::default());
        let mut receiver =
            AccountService::open(receiver_dir.path(), receiver_secrets.clone()).unwrap();
        let receiver_settings = SettingsStore::open(receiver_dir.path()).unwrap();
        let receiver_shared = receiver
            .create(make_imap_account_request(
                "work@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let receiver_shared_id = Uuid::parse_str(&receiver_shared.id).unwrap();
        receiver_settings
            .patch(SettingsPatch {
                profiles: Some(ProfilesSettingsPatch {
                    profiles: Some(vec![MailProfile {
                        account_ids: vec![receiver_shared_id],
                        ..personal
                    }]),
                    active_profile_id: Some(Some(personal_id)),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();

        let dek = VaultDek::generate().unwrap();
        let vault_id = "profiles-test-vault";
        let no_aliases = BTreeMap::new();
        let categories = model::E2eeSyncCategories {
            accounts: false,
            contacts: false,
            secrets: false,
            compose_assets: false,
            organize: false,
            preferences: true,
            openpgp: false,
            network_routes: false,
            offline_cache: false,
        };
        let collected = collect_local_records(
            &source,
            &source_settings,
            &*source_secrets,
            &dek,
            vault_id,
            &categories,
            &no_aliases,
            now_utc_ms(),
            ProfileTransfer::Cloud(None),
        )
        .unwrap();
        let key = record_kinds::PROFILES_KEY;
        let doc = finalize_document(
            &dek,
            vault_id.to_owned(),
            HlcTimestamp::zero().encode(),
            None,
            now_utc_ms(),
            "profile-source".to_owned(),
            E2eeDocumentSource::CloudSync,
            Vec::new(),
            collected.records,
            BTreeMap::new(),
        )
        .unwrap();
        let remote = &doc.records[key];
        let plaintext = crypto::decrypt_record(
            &dek,
            vault_id,
            key,
            &remote.kind,
            &remote.id,
            &remote.hlc,
            remote.deleted,
            remote.schema_version,
            &remote.nonce_b64,
            &remote.ciphertext_b64,
        )
        .unwrap();
        let payload: serde_json::Value = serde_json::from_slice(&plaintext).unwrap();
        assert!(payload.get("activeProfileId").is_none());
        assert_eq!(payload["profiles"][0]["defaultSenderAccountId"], missing.id);

        let mut aliases = BTreeMap::from([(receiver_shared.id, shared.id)]);
        let apply_profiles =
            |receiver: &mut AccountService,
             aliases: &BTreeMap<String, String>,
             record: &model::SyncRecordEnvelope,
             manifest: Option<&BTreeMap<String, model::SyncRecordEnvelope>>| {
                apply_remote_winners(
                    receiver,
                    &receiver_settings,
                    &*receiver_secrets,
                    &dek,
                    vault_id,
                    &[(key.to_owned(), record.clone())],
                    &BTreeMap::new(),
                    &categories,
                    aliases,
                    ProfileTransfer::Cloud(manifest),
                    false,
                )
                .unwrap()
            };
        apply_profiles(&mut receiver, &aliases, remote, None);
        let partial = receiver_settings.get().unwrap().settings.profiles;
        assert_eq!(partial.active_profile_id, Some(personal_id));
        assert_eq!(partial.shortcut_slots, slots);
        assert_eq!(partial.profiles[0].account_ids, vec![receiver_shared_id]);
        assert_eq!(partial.profiles[0].default_sender_account_id, None);

        let local = collect_local_records(
            &receiver,
            &receiver_settings,
            &*receiver_secrets,
            &dek,
            vault_id,
            &categories,
            &aliases,
            now_utc_ms(),
            ProfileTransfer::Cloud(Some(&doc.records)),
        )
        .unwrap();
        assert_eq!(
            &local.records[key], remote,
            "do not publish a lossy projection"
        );
        assert!(
            apply_profiles(&mut receiver, &aliases, remote, None)
                .settings_revision
                .is_none()
        );

        let receiver_new = receiver
            .create(make_imap_account_request(
                "other@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let receiver_new_id = Uuid::parse_str(&receiver_new.id).unwrap();
        aliases.insert(receiver_new.id, missing.id.clone());

        let mut renamed = partial.profiles.clone();
        renamed[1].name = "Family".to_owned();
        receiver_settings
            .patch(SettingsPatch {
                profiles: Some(ProfilesSettingsPatch {
                    profiles: Some(renamed),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        let edited = collect_local_records(
            &receiver,
            &receiver_settings,
            &*receiver_secrets,
            &dek,
            vault_id,
            &categories,
            &aliases,
            now_utc_ms(),
            ProfileTransfer::Cloud(Some(&doc.records)),
        )
        .unwrap();
        let edited_profile_record = &edited.records[key];
        let applied_to_source = apply_remote_winners(
            &mut source,
            &source_settings,
            &*source_secrets,
            &dek,
            vault_id,
            &[(key.to_owned(), edited_profile_record.clone())],
            &BTreeMap::new(),
            &categories,
            &no_aliases,
            ProfileTransfer::Cloud(None),
            false,
        )
        .unwrap();
        assert!(applied_to_source.settings_revision.is_some());
        let source_profiles = source_settings.get().unwrap().settings.profiles;
        assert_eq!(source_profiles.profiles[1].name, "Family");
        assert_eq!(source_profiles.profiles[0].account_ids.len(), 2);
        assert_eq!(
            source_profiles.profiles[0].default_sender_account_id,
            Some(missing_id)
        );
        assert_eq!(source_profiles.active_profile_id, Some(work_id));

        apply_profiles(&mut receiver, &aliases, edited_profile_record, None);
        let restored = receiver_settings.get().unwrap().settings.profiles;
        assert_eq!(restored.profiles[0].account_ids.len(), 2);
        assert_eq!(
            restored.profiles[0].default_sender_account_id,
            Some(receiver_new_id)
        );
        assert_eq!(restored.active_profile_id, Some(personal_id));

        let tombstone_key = format!("account:{}", missing.id);
        let (nonce_b64, ciphertext_b64) = crypto::encrypt_record(
            &dek,
            vault_id,
            &tombstone_key,
            record_kinds::ACCOUNT,
            &missing.id,
            &remote.hlc,
            true,
            collector::CURRENT_SCHEMA_VERSION,
            b"",
        )
        .unwrap();
        let retired_manifest = BTreeMap::from([(
            tombstone_key.clone(),
            model::SyncRecordEnvelope {
                kind: record_kinds::ACCOUNT.to_owned(),
                id: missing.id,
                schema_version: collector::CURRENT_SCHEMA_VERSION,
                hlc: remote.hlc.clone(),
                deleted: true,
                deleted_at_ms: Some(now_utc_ms()),
                nonce_b64,
                ciphertext_b64,
            },
        )]);
        apply_profiles(
            &mut receiver,
            &aliases,
            edited_profile_record,
            Some(&retired_manifest),
        );
        let retired = receiver_settings.get().unwrap().settings.profiles;
        assert_eq!(retired.profiles[0], partial.profiles[0]);
        assert_eq!(retired.profiles[1].name, "Family");
        assert_eq!(retired.shortcut_slots, slots);
        assert_eq!(
            receiver.list().unwrap().len(),
            2,
            "keep cached mail accounts"
        );
        assert!(
            receiver
                .storage()
                .list_e2ee_sync_records()
                .unwrap()
                .iter()
                .all(|row| row.record_key != tombstone_key),
            "the account is outside the enabled sync categories"
        );

        // The manifest no longer contains the expired tombstone, but this
        // device has already observed it and must not revive the membership.
        apply_profiles(
            &mut receiver,
            &aliases,
            edited_profile_record,
            Some(&BTreeMap::new()),
        );
        assert_eq!(receiver_settings.get().unwrap().settings.profiles, retired);
    }

    #[test]
    fn cloud_account_groups_remap_accounts_preserve_unavailable_members_and_adopt_passthrough() {
        use crate::{AccountGroup, LayoutSettingsPatch};
        use std::collections::HashSet;

        let source_dir = TempDir::new().unwrap();
        let source_secrets = Arc::new(MemorySecrets::default());
        let mut source = AccountService::open(source_dir.path(), source_secrets.clone()).unwrap();
        let source_settings = SettingsStore::open(source_dir.path()).unwrap();
        let shared = source
            .create(make_imap_account_request(
                "shared@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let missing = source
            .create(make_imap_account_request(
                "missing@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let flat = source
            .create(make_imap_account_request(
                "flat@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let shared_id = Uuid::parse_str(&shared.id).unwrap();
        let missing_id = Uuid::parse_str(&missing.id).unwrap();
        let flat_id = Uuid::parse_str(&flat.id).unwrap();
        let group_id = Uuid::new_v4();

        source_settings
            .patch(SettingsPatch {
                layout: Some(LayoutSettingsPatch {
                    account_groups: Some(vec![AccountGroup {
                        id: group_id,
                        name: "Work".into(),
                        color: Some("#2563eb".into()),
                        account_ids: vec![shared_id, missing_id],
                    }]),
                    account_tree_order: Some(vec![
                        format!("account:{flat_id}"),
                        format!("group:{group_id}"),
                    ]),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();

        let receiver_dir = TempDir::new().unwrap();
        let receiver_secrets = Arc::new(MemorySecrets::default());
        let mut receiver =
            AccountService::open(receiver_dir.path(), receiver_secrets.clone()).unwrap();
        let receiver_settings = SettingsStore::open(receiver_dir.path()).unwrap();
        let receiver_shared = receiver
            .create(make_imap_account_request(
                "shared@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let receiver_flat = receiver
            .create(make_imap_account_request(
                "flat@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let receiver_shared_id = Uuid::parse_str(&receiver_shared.id).unwrap();
        let receiver_flat_id = Uuid::parse_str(&receiver_flat.id).unwrap();

        let dek = VaultDek::generate().unwrap();
        let vault_id = "account-groups-test-vault";
        let no_aliases = BTreeMap::new();
        let categories = model::E2eeSyncCategories {
            accounts: false,
            contacts: false,
            secrets: false,
            compose_assets: false,
            organize: false,
            preferences: true,
            openpgp: false,
            network_routes: false,
            offline_cache: false,
        };
        let collected = collect_local_records(
            &source,
            &source_settings,
            &*source_secrets,
            &dek,
            vault_id,
            &categories,
            &no_aliases,
            now_utc_ms(),
            ProfileTransfer::Cloud(None),
        )
        .unwrap();
        let key = record_kinds::ACCOUNT_GROUPS_KEY;
        let doc = finalize_document(
            &dek,
            vault_id.to_owned(),
            HlcTimestamp::zero().encode(),
            None,
            now_utc_ms(),
            "groups-source".to_owned(),
            E2eeDocumentSource::CloudSync,
            Vec::new(),
            collected.records,
            BTreeMap::new(),
        )
        .unwrap();
        let remote = &doc.records[key];

        // Simulate a future build adding unknown per-group metadata; lenient wire decoder must accept it.
        let future_bytes = serde_json::to_vec(&serde_json::json!({
            "groups": [{
                "id": group_id,
                "name": "Future",
                "color": "#2563eb",
                "accountIds": [shared_id, missing_id],
                "futureBadge": "star",
                "nested": { "flag": true }
            }],
            "treeOrder": [format!("account:{flat_id}"), format!("group:{group_id}")]
        }))
        .unwrap();
        let decoded_future = collector::decode_account_groups_bytes(&future_bytes).unwrap();
        assert_eq!(decoded_future.groups[0].name, "Future");
        assert_eq!(
            decoded_future.groups[0].account_ids,
            vec![shared_id, missing_id]
        );

        // Put `missing_top` at index 0 before `group_id` so we verify relative position preservation.
        let missing_top = Uuid::new_v4();
        let leading_bytes = serde_json::to_vec(&serde_json::json!({
            "groups": [{
                "id": group_id,
                "name": "Work",
                "color": "#2563eb",
                "accountIds": [shared_id, missing_id]
            }],
            "treeOrder": [
                format!("account:{missing_top}"),
                format!("account:{flat_id}"),
                format!("group:{group_id}")
            ]
        }))
        .unwrap();
        let (lead_nonce, lead_ct) = crypto::encrypt_record(
            &dek,
            vault_id,
            key,
            record_kinds::ACCOUNT_GROUPS,
            "singleton",
            &remote.hlc,
            false,
            collector::CURRENT_SCHEMA_VERSION,
            &leading_bytes,
        )
        .unwrap();
        let leading_remote = model::SyncRecordEnvelope {
            nonce_b64: lead_nonce,
            ciphertext_b64: lead_ct,
            ..remote.clone()
        };
        let mut leading_records = doc.records.clone();
        leading_records.insert(key.to_owned(), leading_remote.clone());

        let aliases = BTreeMap::from([
            (receiver_shared.id.clone(), shared.id.clone()),
            (receiver_flat.id.clone(), flat.id.clone()),
        ]);
        let apply_groups =
            |receiver: &mut AccountService,
             record: &model::SyncRecordEnvelope,
             manifest: Option<&BTreeMap<String, model::SyncRecordEnvelope>>| {
                apply_remote_winners(
                    receiver,
                    &receiver_settings,
                    &*receiver_secrets,
                    &dek,
                    vault_id,
                    &[(key.to_owned(), record.clone())],
                    &BTreeMap::new(),
                    &categories,
                    &aliases,
                    ProfileTransfer::Cloud(manifest),
                    false,
                )
                .unwrap()
            };

        apply_groups(&mut receiver, remote, None);
        let partial = receiver_settings.get().unwrap().settings.layout;
        assert_eq!(partial.account_groups.len(), 1);
        assert_eq!(partial.account_groups[0].id, group_id);
        assert_eq!(partial.account_groups[0].name, "Work");
        assert_eq!(
            partial.account_groups[0].account_ids,
            vec![receiver_shared_id]
        );
        assert_eq!(
            partial.account_tree_order,
            vec![
                format!("account:{receiver_flat_id}"),
                format!("group:{group_id}")
            ]
        );

        // Steady-state re-collect must match remote verbatim (zero dirty writes / HLC ping-pong).
        let steady = collect_local_records(
            &receiver,
            &receiver_settings,
            &*receiver_secrets,
            &dek,
            vault_id,
            &categories,
            &aliases,
            now_utc_ms(),
            ProfileTransfer::Cloud(Some(&doc.records)),
        )
        .unwrap();
        assert_eq!(&steady.records[key], remote);
        assert!(
            apply_groups(&mut receiver, remote, None)
                .settings_revision
                .is_none()
        );

        // Receiver edits group name without having `missing`: StoredAccountGroupsProjection must preserve `missing`.
        let mut renamed = partial.account_groups.clone();
        renamed[0].name = "Office".into();
        receiver_settings
            .patch(SettingsPatch {
                layout: Some(LayoutSettingsPatch {
                    account_groups: Some(renamed),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        let edited = collect_local_records(
            &receiver,
            &receiver_settings,
            &*receiver_secrets,
            &dek,
            vault_id,
            &categories,
            &aliases,
            now_utc_ms(),
            ProfileTransfer::Cloud(Some(&doc.records)),
        )
        .unwrap();
        let edited_record = &edited.records[key];
        apply_remote_winners(
            &mut source,
            &source_settings,
            &*source_secrets,
            &dek,
            vault_id,
            &[(key.to_owned(), edited_record.clone())],
            &BTreeMap::new(),
            &categories,
            &no_aliases,
            ProfileTransfer::Cloud(None),
            false,
        )
        .unwrap();
        let source_layout = source_settings.get().unwrap().settings.layout;
        assert_eq!(source_layout.account_groups[0].name, "Office");
        assert_eq!(
            source_layout.account_groups[0].account_ids,
            vec![shared_id, missing_id]
        );
        assert_eq!(
            source_layout.account_tree_order,
            vec![format!("account:{flat_id}"), format!("group:{group_id}")]
        );

        // Verify leading unavailable top-level account keeps index 0 (not moved to the end).
        let mut leading_portable = collector::decode_account_groups_bytes(&leading_bytes).unwrap();
        leading_portable
            .tree_order
            .retain(|token| token != &format!("account:{missing_top}"));
        let leading_remote_decoded =
            collector::decode_account_groups_bytes(&leading_bytes).unwrap();
        collector::preserve_unavailable_account_groups(
            &mut leading_portable,
            leading_remote_decoded,
            &HashSet::from([shared.id.clone(), flat.id.clone()]),
            &HashSet::new(),
            None,
        );
        assert_eq!(
            leading_portable.tree_order,
            vec![
                format!("account:{missing_top}"),
                format!("account:{flat_id}"),
                format!("group:{group_id}"),
            ]
        );
        let _ = leading_records;
    }

    #[tokio::test]
    async fn cloud_sync_manager_adopts_legacy_account_groups_passthrough() {
        let _gist_lock = GIST_TEST_LOCK.lock().await;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stored: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));
        let stored_srv = stored.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let stored = stored_srv.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 512 * 1024];
                    let mut n = 0usize;
                    let header_end = loop {
                        let Ok(read) = sock.read(&mut buf[n..]).await else {
                            return;
                        };
                        if read == 0 {
                            return;
                        }
                        n += read;
                        if let Some(pos) = buf[..n].windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let headers = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let content_len: usize = headers
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse().ok())?
                        })
                        .unwrap_or(0);
                    while n < header_end + content_len {
                        let Ok(read) = sock.read(&mut buf[n..]).await else {
                            return;
                        };
                        if read == 0 {
                            break;
                        }
                        n += read;
                    }
                    let method = headers
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().next())
                        .unwrap_or("");
                    let body = &buf[header_end..n.min(header_end + content_len)];
                    let resp_body = match method {
                        "POST" | "PATCH" => {
                            let val: serde_json::Value = serde_json::from_slice(body).unwrap();
                            let content = val["files"]["mailx-sync.v1.json"]["content"]
                                .as_str()
                                .unwrap()
                                .to_owned();
                            *stored.lock().unwrap() = Some(content.clone());
                            serde_json::json!({
                                "id": "gist-groups-pt",
                                "updated_at": "2026-12-10T01:00:00Z",
                                "files": {
                                    "mailx-sync.v1.json": { "content": content, "truncated": false }
                                }
                            })
                            .to_string()
                        }
                        "GET" => {
                            let content = stored.lock().unwrap().clone();
                            match content {
                                Some(c) => serde_json::json!({
                                    "id": "gist-groups-pt",
                                    "updated_at": "2026-12-10T01:00:00Z",
                                    "files": {
                                        "mailx-sync.v1.json": { "content": c, "truncated": false }
                                    }
                                })
                                .to_string(),
                                None => {
                                    let resp = "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}";
                                    let _ = sock.write_all(resp.as_bytes()).await;
                                    return;
                                }
                            }
                        }
                        _ => "{}".to_owned(),
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"etag-{}\"\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{resp_body}",
                        resp_body.len(),
                        resp_body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let _api_guard =
            transport::gist::override_github_api_base_for_test(format!("http://{addr}/gists"));
        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();
        let acc_a = core_a
            .create_account(make_imap_account_request(
                "pt@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let acc_a_id = Uuid::parse_str(&acc_a.id).unwrap();
        let group_id = Uuid::new_v4();
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(SettingsPatch {
                layout: Some(crate::LayoutSettingsPatch {
                    account_groups: Some(vec![crate::AccountGroup {
                        id: group_id,
                        name: "Migrated".into(),
                        color: Some("#2563eb".into()),
                        account_ids: vec![acc_a_id],
                    }]),
                    account_tree_order: Some(vec![format!("group:{group_id}")]),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::GithubGist {
                    gist_id: String::new(),
                    filename: "mailx-sync.v1.json".into(),
                    api_url: String::new(),
                    token: SecretUpdate::Replace {
                        value: SecretValue::new("ghp_a".into()),
                    },
                    allow_insecure_http: false,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("pt-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop_events,
        )
        .unwrap();
        let acc_b = core_b
            .create_account(make_imap_account_request(
                "pt@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let acc_b_id = Uuid::parse_str(&acc_b.id).unwrap();
        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::GithubGist {
                    gist_id: "gist-groups-pt".into(),
                    filename: "mailx-sync.v1.json".into(),
                    api_url: String::new(),
                    token: SecretUpdate::Replace {
                        value: SecretValue::new("ghp_b".into()),
                    },
                    allow_insecure_http: false,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        let _ = core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("pt-pass".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();

        // Seed the remote envelope into local passthrough table to emulate upgrading from v0.10.x.
        let remote_raw = stored.lock().unwrap().clone().unwrap();
        let remote_doc: SyncDocument = serde_json::from_str(&remote_raw).unwrap();
        let env = remote_doc.records[record_kinds::ACCOUNT_GROUPS_KEY].clone();
        {
            let svc = core_b.accounts().unwrap();
            svc.storage()
                .replace_e2ee_passthrough(&[(record_kinds::ACCOUNT_GROUPS_KEY.to_owned(), env)])
                .unwrap();
        }
        core_b.e2ee_sync().run_now().await.unwrap();

        let leftover_pt = core_b
            .accounts()
            .unwrap()
            .storage()
            .list_e2ee_passthrough()
            .unwrap();
        assert!(!leftover_pt.contains_key(record_kinds::ACCOUNT_GROUPS_KEY));
        let layout_b = core_b
            .e2ee_sync()
            .settings_store()
            .get()
            .unwrap()
            .settings
            .layout;
        assert_eq!(layout_b.account_groups.len(), 1);
        assert_eq!(layout_b.account_groups[0].name, "Migrated");
        assert_eq!(layout_b.account_groups[0].account_ids, vec![acc_b_id]);
    }

    #[test]
    fn backup_roundtrip_redacts_secrets_by_default_and_demotes_dangerous_connections() {
        let src_dir = TempDir::new().unwrap();
        let src_secrets = Arc::new(MemorySecrets::default());
        let mut src_svc = AccountService::open(src_dir.path(), src_secrets.clone()).unwrap();
        let src_settings = SettingsStore::open(src_dir.path()).unwrap();

        // Create one safe TLS account and one plaintext dangerous account + a tag + a sender rule.
        let safe = src_svc
            .create(make_imap_account_request(
                "safe@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let plain = src_svc
            .create(make_imap_account_request(
                "plain@example.test",
                TlsMode::Plaintext,
            ))
            .unwrap();
        src_svc
            .create_mail_tag(&crate::mail::CreateMailTagRequest {
                name: "VIP".into(),
                color: "#d97706".into(),
            })
            .unwrap();
        src_svc
            .set_sender_rule(
                "boss@example.test",
                crate::mail::SenderRuleState {
                    is_priority: true,
                    ..Default::default()
                },
            )
            .unwrap();

        // 1. Export WITHOUT secrets
        let bak_no_sec = export_backup_bytes(
            &src_svc,
            &src_settings,
            &*src_secrets,
            "backup-pass-1",
            false,
            E2eeDocumentSource::ManualBackup,
            Some(KdfParams::generate_fast_for_test().unwrap()),
        )
        .unwrap();

        // Import into fresh device
        let dst_dir = TempDir::new().unwrap();
        let dst_secrets = Arc::new(MemorySecrets::default());
        let mut dst_svc = AccountService::open(dst_dir.path(), dst_secrets.clone()).unwrap();
        let dst_settings = SettingsStore::open(dst_dir.path()).unwrap();

        let preview = preview_backup_bytes(
            &dst_svc,
            &bak_no_sec,
            VaultUnlock::Passphrase("backup-pass-1"),
        )
        .unwrap();
        assert_eq!(preview.format_version, SUPPORTED_FORMAT_VERSION);
        assert_eq!(preview.app_version.as_deref(), Some(CURRENT_APP_VERSION));
        assert_eq!(preview.source_kind, Some(E2eeDocumentSource::ManualBackup));
        assert!(preview.created_at_ms.is_some());
        assert!(preview.updated_at_ms > 0);
        assert!(!preview.updated_by_device.is_empty());
        assert_eq!(preview.passthrough_record_count, 0);
        assert_eq!(preview.remote_account_count, 2);
        assert_eq!(preview.remote_tag_count, 1);
        assert_eq!(preview.remote_rule_count, 1);
        assert!(!preview.has_remote_secrets);

        let (outcome, _, _, _) = import_backup_bytes(
            &mut dst_svc,
            &dst_settings,
            &*dst_secrets,
            dst_dir.path(),
            &bak_no_sec,
            VaultUnlock::Passphrase("backup-pass-1"),
            "backup-pass-1",
            E2eeMergeStrategy::Merge,
        )
        .unwrap();
        assert!(outcome.applied_records >= 4);

        // Plaintext dangerous account MUST require local security confirmation!
        assert!(
            outcome
                .accounts_needing_security_confirmation
                .iter()
                .any(|n| n.contains("plain@example.test"))
        );

        // Safe account password must NOT have been copied when include_secrets=false.
        let restored_safe = dst_svc.get(&safe.id).unwrap();
        match restored_safe.authentication {
            AccountAuthenticationSummary::Password(p) => {
                assert!(!p.imap.password_configured);
            }
            other => panic!("unexpected auth summary: {other:?}"),
        }

        // Plaintext account must have NeedsConfirmation trust.
        let restored_plain = dst_svc.get(&plain.id).unwrap();
        match restored_plain.authentication {
            AccountAuthenticationSummary::Password(p) => {
                assert_eq!(p.imap.trust, CredentialTrust::NeedsConfirmation);
            }
            other => panic!("unexpected auth summary: {other:?}"),
        }

        // 2. Export WITH secrets -> safe account password IS restored on fresh device.
        let bak_with_sec = export_backup_bytes(
            &src_svc,
            &src_settings,
            &*src_secrets,
            "backup-pass-2",
            true,
            E2eeDocumentSource::ManualBackup,
            Some(KdfParams::generate_fast_for_test().unwrap()),
        )
        .unwrap();
        let dst2_dir = TempDir::new().unwrap();
        let dst2_secrets = Arc::new(MemorySecrets::default());
        let mut dst2_svc = AccountService::open(dst2_dir.path(), dst2_secrets.clone()).unwrap();
        let dst2_settings = SettingsStore::open(dst2_dir.path()).unwrap();
        let preview2 = preview_backup_bytes(
            &dst2_svc,
            &bak_with_sec,
            VaultUnlock::Passphrase("backup-pass-2"),
        )
        .unwrap();
        assert!(preview2.has_remote_secrets);
        let _ = import_backup_bytes(
            &mut dst2_svc,
            &dst2_settings,
            &*dst2_secrets,
            dst2_dir.path(),
            &bak_with_sec,
            VaultUnlock::Passphrase("backup-pass-2"),
            "backup-pass-2",
            E2eeMergeStrategy::Merge,
        )
        .unwrap();
        let restored_safe2 = dst2_svc.get(&safe.id).unwrap();
        match restored_safe2.authentication {
            AccountAuthenticationSummary::Password(p) => {
                assert!(p.imap.password_configured);
            }
            other => panic!("unexpected auth summary: {other:?}"),
        }
    }

    #[test]
    fn higher_app_version_with_same_format_and_passthrough_records_previews_and_merges_cleanly() {
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let svc = AccountService::open(dir.path(), secrets).unwrap();

        let dek = VaultDek::generate().unwrap();
        let vault_id = "vault-future-app";
        let slot = wrap_dek_with_passphrase(
            vault_id,
            SUPPORTED_FORMAT_VERSION,
            "slot_primary",
            "pass",
            &dek,
            KdfParams::generate_fast_for_test().unwrap(),
        )
        .unwrap();

        let (nonce, ct) = crypto::encrypt_record(
            &dek,
            vault_id,
            "future_kind:x1",
            "future_kind",
            "x1",
            "1700000000500-0000-dev_future",
            false,
            1,
            b"{}",
        )
        .unwrap();
        let mut records = BTreeMap::new();
        records.insert(
            "future_kind:x1".to_owned(),
            model::SyncRecordEnvelope {
                kind: "future_kind".to_owned(),
                id: "x1".to_owned(),
                schema_version: 1,
                hlc: "1700000000500-0000-dev_future".to_owned(),
                deleted: false,
                deleted_at_ms: None,
                nonce_b64: nonce,
                ciphertext_b64: ct,
            },
        );

        let meta = DocumentEnvelopeMeta {
            app_version: Some("99.1.0"),
            created_at_ms: Some(1_700_000_000_000),
            source_kind: Some(E2eeDocumentSource::ManualBackup),
        };
        let mac = compute_document_mac(
            &dek,
            SUPPORTED_FORMAT_VERSION,
            vault_id,
            &HlcTimestamp::zero().encode(),
            &meta,
            &records,
        )
        .unwrap();
        let doc = SyncDocument {
            format: FORMAT_NAME.to_owned(),
            format_version: SUPPORTED_FORMAT_VERSION,
            vault_id: vault_id.to_owned(),
            app_version: Some("99.1.0".to_owned()),
            created_at_ms: Some(1_700_000_000_000),
            source_kind: Some(E2eeDocumentSource::ManualBackup),
            tombstone_gc_watermark_hlc: HlcTimestamp::zero().encode(),
            updated_at_ms: 1_700_000_000_500,
            updated_by_device: "dev_future".to_owned(),
            document_mac_b64: mac,
            key_slots: vec![slot],
            records,
            inline_blobs: BTreeMap::new(),
        };

        // Higher appVersion with same formatVersion MUST validate and preview cleanly.
        validate_remote_document(&doc, &dek).unwrap();
        let preview = preview_remote_document(&svc, &doc, &dek, false).unwrap();
        assert_eq!(preview.format_version, SUPPORTED_FORMAT_VERSION);
        assert_eq!(preview.app_version.as_deref(), Some("99.1.0"));
        assert_eq!(preview.source_kind, Some(E2eeDocumentSource::ManualBackup));
        assert_eq!(preview.created_at_ms, Some(1_700_000_000_000));
        assert_eq!(preview.updated_at_ms, 1_700_000_000_500);
        assert_eq!(preview.updated_by_device, "dev_future");
        assert_eq!(preview.passthrough_record_count, 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn first_join_gist_merge_across_two_mailx_cores_reconciles_accounts_without_deadlock() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let stored: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stored_bg = stored.clone();
        let server_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let stored = stored_bg.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let header_str = String::from_utf8_lossy(&buf[..pos]);
                            for line in header_str.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = header_end else {
                        return;
                    };
                    let header_str = String::from_utf8_lossy(&buf[..end]);
                    let method = header_str
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().next())
                        .unwrap_or("");
                    let body = &buf[end..buf.len().min(end + content_len)];
                    let resp_body = match method {
                        "POST" | "PATCH" => {
                            let val: serde_json::Value = serde_json::from_slice(body).unwrap();
                            let content = val["files"]["mailx-sync.v1.json"]["content"]
                                .as_str()
                                .unwrap()
                                .to_owned();
                            *stored.lock().unwrap() = Some(content.clone());
                            serde_json::json!({
                                "id": "gist-e2e-1",
                                "updated_at": "2026-12-10T01:00:00Z",
                                "files": {
                                    "mailx-sync.v1.json": {
                                        "content": content,
                                        "truncated": false
                                    }
                                }
                            })
                            .to_string()
                        }
                        "GET" => {
                            let content = stored.lock().unwrap().clone();
                            match content {
                                Some(c) => serde_json::json!({
                                    "id": "gist-e2e-1",
                                    "updated_at": "2026-12-10T01:00:00Z",
                                    "files": {
                                        "mailx-sync.v1.json": {
                                            "content": c,
                                            "truncated": false
                                        }
                                    }
                                })
                                .to_string(),
                                None => {
                                    let resp = "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}";
                                    let _ = sock.write_all(resp.as_bytes()).await;
                                    return;
                                }
                            }
                        }
                        _ => "{}".to_owned(),
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"etag-{}\"\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{resp_body}",
                        resp_body.len(),
                        resp_body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let _gist_lock = GIST_TEST_LOCK.lock().await;
        let _api_guard =
            transport::gist::override_github_api_base_for_test(format!("http://{addr}/gists"));

        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let dir_a = TempDir::new().unwrap();
        let secrets_a = Arc::new(MemorySecrets::default());
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            secrets_a,
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();

        let mut req_alice_a = make_imap_account_request("alice@example.test", TlsMode::Implicit);
        req_alice_a.config.display_name = "Alice (From A)".into();
        let alice_a = core_a.create_account(req_alice_a).unwrap();
        let alice_a_id = Uuid::parse_str(&alice_a.id).unwrap();
        let work = MailProfile {
            id: Uuid::new_v4(),
            name: "Work".into(),
            color: "#2563eb".into(),
            account_ids: vec![alice_a_id],
            default_sender_account_id: Some(alice_a_id),
        };
        let slots = vec![None, Some(work.id)];
        let settings_a = core_a.e2ee_sync().settings_store();
        settings_a
            .patch(SettingsPatch {
                profiles: Some(ProfilesSettingsPatch {
                    profiles: Some(vec![work.clone()]),
                    shortcut_slots: Some(slots.clone()),
                    active_profile_id: Some(Some(work.id)),
                }),
                ..Default::default()
            })
            .unwrap();
        core_a
            .create_mail_tag(
                &crate::mail::CreateMailTagRequest {
                    name: "FromA".into(),
                    color: "#2563eb".into(),
                },
                crate::events::MailChangeSource::User,
            )
            .unwrap();
        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::GithubGist {
                    gist_id: String::new(),
                    filename: "mailx-sync.v1.json".into(),
                    api_url: String::new(),
                    token: SecretUpdate::Replace {
                        value: SecretValue::new("ghp_device_a".into()),
                    },
                    allow_insecure_http: false,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();

        let init_a = tokio::time::timeout(
            Duration::from_secs(15),
            core_a
                .e2ee_sync()
                .setup_or_unlock(E2eeSetupOrUnlockRequest {
                    passphrase: SecretValue::new("shared-vault-pass".into()),
                    recovery_key: None,
                    confirm_merge: None,
                }),
        )
        .await
        .expect("Device A initial setup must not hang")
        .unwrap();
        let E2eeSetupOrUnlockOutcome::Ready {
            status: status_a,
            created_new_vault: created_a,
            recovery_key: key_a,
        } = init_a
        else {
            panic!("expected Ready on empty remote vault");
        };
        assert!(created_a);
        assert_eq!(key_a.as_ref().map(|k| k.words.len()), Some(24));
        assert_eq!(status_a.phase, E2eeSyncPhase::Idle);
        assert!(status_a.last_sync_at.is_some());

        // Device B already has `alice@example.test` (different UUID) + local-only `bob@example.test`
        let dir_b = TempDir::new().unwrap();
        let secrets_b = Arc::new(MemorySecrets::default());
        let core_b =
            crate::MailxCore::open(dir_b.path(), secrets_b, Handle::current(), noop_events)
                .unwrap();
        core_b
            .create_account(make_imap_account_request(
                "alice@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        core_b
            .create_account(make_imap_account_request(
                "bob@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        core_b
            .create_mail_tag(
                &crate::mail::CreateMailTagRequest {
                    name: "FromB".into(),
                    color: "#16a34a".into(),
                },
                crate::events::MailChangeSource::User,
            )
            .unwrap();
        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::GithubGist {
                    gist_id: "gist-e2e-1".into(),
                    filename: "mailx-sync.v1.json".into(),
                    api_url: String::new(),
                    token: SecretUpdate::Replace {
                        value: SecretValue::new("ghp_device_b".into()),
                    },
                    allow_insecure_http: false,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();

        // Step 1 on Device B: preview conflict returns NeedsMergeConfirmation
        let preview_outcome = tokio::time::timeout(
            Duration::from_secs(15),
            core_b
                .e2ee_sync()
                .setup_or_unlock(E2eeSetupOrUnlockRequest {
                    passphrase: SecretValue::new("shared-vault-pass".into()),
                    recovery_key: None,
                    confirm_merge: None,
                }),
        )
        .await
        .expect("Device B preview must not hang")
        .unwrap();
        let E2eeSetupOrUnlockOutcome::NeedsMergeConfirmation { preview } = preview_outcome else {
            panic!("expected NeedsMergeConfirmation when Device B has local accounts");
        };
        assert_eq!(
            preview.duplicate_account_emails,
            vec!["alice@example.test".to_owned()]
        );

        // Step 2 on Device B: confirm Merge (first option). Before the `on_accounts_reconcile`
        // lock-drop fix, this deadlocked permanently inside `SyncManager::restart`.
        let merged_b = tokio::time::timeout(
            Duration::from_secs(15),
            core_b
                .e2ee_sync()
                .setup_or_unlock(E2eeSetupOrUnlockRequest {
                    passphrase: SecretValue::new("shared-vault-pass".into()),
                    recovery_key: None,
                    confirm_merge: Some(E2eeMergeStrategy::Merge),
                }),
        )
        .await
        .expect("Device B first-join merge must not deadlock")
        .unwrap();
        let E2eeSetupOrUnlockOutcome::Ready {
            status: status_b,
            created_new_vault: created_b,
            recovery_key: key_b,
        } = merged_b
        else {
            panic!("expected Ready after confirming merge");
        };
        assert!(!created_b);
        assert!(key_b.is_none());
        assert_eq!(status_b.phase, E2eeSyncPhase::Idle);
        assert!(status_b.last_sync_at.is_some());

        let accts_b = core_b.accounts_list().unwrap();
        assert_eq!(
            accts_b.len(),
            2,
            "alice must be deduplicated, not duplicated"
        );
        let alice_b = accts_b
            .iter()
            .find(|a| a.email_address == "alice@example.test")
            .unwrap();
        assert_eq!(
            alice_b.display_name, "Alice (From A)",
            "first-join Merge should adopt established remote account fields over untracked local copy"
        );
        let alice_b_id = Uuid::parse_str(&alice_b.id).unwrap();
        assert_ne!(alice_b_id, alice_a_id);
        let profiles_b = core_b
            .e2ee_sync()
            .settings_store()
            .get()
            .unwrap()
            .settings
            .profiles;
        assert_eq!(profiles_b.active_profile_id, None);
        assert_eq!(profiles_b.shortcut_slots, slots);
        assert_eq!(
            profiles_b.profiles,
            [MailProfile {
                account_ids: vec![alice_b_id],
                default_sender_account_id: Some(alice_b_id),
                ..work.clone()
            }]
        );
        let tags_b: Vec<String> = core_b
            .list_mail_tags()
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert!(tags_b.contains(&"FromA".to_owned()));
        assert!(tags_b.contains(&"FromB".to_owned()));

        // Step 3: Device A syncs again -> pulls Bob & FromB without duplicating Alice or deadlocking!
        let status_a2 = tokio::time::timeout(Duration::from_secs(15), core_a.e2ee_sync().run_now())
            .await
            .expect("Device A follow-up sync must not deadlock")
            .unwrap();
        assert_eq!(status_a2.phase, E2eeSyncPhase::Idle);
        let profiles_a = settings_a.get().unwrap().settings.profiles;
        assert_eq!(profiles_a.active_profile_id, Some(work.id));
        assert_eq!(profiles_a.profiles, [work]);
        let accts_a = core_a.accounts_list().unwrap();
        assert_eq!(
            accts_a.len(),
            2,
            "Device A must have alice + bob without duplicates"
        );
        let tags_a: Vec<String> = core_a
            .list_mail_tags()
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert!(tags_a.contains(&"FromA".to_owned()));
        assert!(tags_a.contains(&"FromB".to_owned()));

        server_task.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn restore_from_remote_writes_safety_snapshot_discards_local_dirty_and_restores_vault_state()
     {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let stored: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stored_bg = stored.clone();
        let server_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let stored = stored_bg.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let header_str = String::from_utf8_lossy(&buf[..pos]);
                            for line in header_str.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = header_end else {
                        return;
                    };
                    let header_str = String::from_utf8_lossy(&buf[..end]);
                    let method = header_str
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().next())
                        .unwrap_or("");
                    let body = &buf[end..buf.len().min(end + content_len)];
                    match method {
                        "MKCOL" => {
                            let _ = sock
                                .write_all(
                                    b"HTTP/1.1 201 Created\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                )
                                .await;
                        }
                        "PUT" => {
                            *stored.lock().unwrap() = Some(body.to_vec());
                            let resp = format!(
                                "HTTP/1.1 201 Created\r\nETag: \"v-{}\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                body.len()
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                        "GET" => {
                            let data = stored.lock().unwrap().clone();
                            match data {
                                Some(bytes) => {
                                    let head = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"v-{}\"\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                                        bytes.len(),
                                        bytes.len()
                                    );
                                    let _ = sock.write_all(head.as_bytes()).await;
                                    let _ = sock.write_all(&bytes).await;
                                }
                                None => {
                                    let _ = sock
                                        .write_all(
                                            b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                        )
                                        .await;
                                }
                            }
                        }
                        _ => {
                            let _ = sock
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                )
                                .await;
                        }
                    }
                });
            }
        });

        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let core =
            crate::MailxCore::open(dir.path(), secrets.clone(), Handle::current(), noop_events)
                .unwrap();

        let mut req_alice = make_imap_account_request("alice@example.test", TlsMode::Implicit);
        req_alice.config.display_name = "Alice Remote".into();
        let alice = core.create_account(req_alice).unwrap();
        let remote_tag = core
            .create_mail_tag(
                &crate::mail::CreateMailTagRequest {
                    name: "RemoteTag".into(),
                    color: "#2563eb".into(),
                },
                crate::events::MailChangeSource::User,
            )
            .unwrap();

        core.e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::Webdav {
                    url: format!("http://{addr}/dav/"),
                    remote_path: "mailx/mailx-sync.v1.json".into(),
                    username: "alice".into(),
                    password: SecretUpdate::Replace {
                        value: SecretValue::new("dav-pass".into()),
                    },
                    allow_insecure_http: true,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();

        let init = core
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("restore-vault-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        assert!(matches!(init, E2eeSetupOrUnlockOutcome::Ready { .. }));

        // Make unsynced local mutations: rename remote tag, add a local-only tag, and edit account display name.
        core.update_mail_tag(
            &crate::mail::UpdateMailTagRequest {
                id: remote_tag.id.clone(),
                name: Some("LocallyRenamed".into()),
                color: Some("#ef4444".into()),
            },
            crate::events::MailChangeSource::User,
        )
        .unwrap();
        core.create_mail_tag(
            &crate::mail::CreateMailTagRequest {
                name: "UnsyncedLocalOnly".into(),
                color: "#16a34a".into(),
            },
            crate::events::MailChangeSource::User,
        )
        .unwrap();
        core.update_account_profile(crate::accounts::types::UpdateProfileRequest {
            account_id: alice.id.clone(),
            profile: crate::accounts::types::AccountProfileInput {
                display_name: "Alice Unsynced Local".into(),
                color: None,
                sender_name: None,
                use_provider_icon: true,
                sync_window: None,
                sync_interval: None,
                offline_window: None,
            },
        })
        .unwrap();

        // Restore from remote -> discards unsynced local changes, restores remote vault state,
        // writes a decryptable local `.mailxbak` safety snapshot first, and clears pending_changes.
        let restored = core.e2ee_sync().restore_from_remote().await.unwrap();
        assert_eq!(restored.phase, E2eeSyncPhase::Idle);
        assert_eq!(restored.pending_changes, 0);

        let tags_after: Vec<String> = core
            .list_mail_tags()
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(tags_after, vec!["RemoteTag".to_owned()]);

        let alice_after = core
            .accounts_list()
            .unwrap()
            .into_iter()
            .find(|a| a.id == alice.id)
            .unwrap();
        assert_eq!(alice_after.display_name, "Alice Remote");

        // Verify local pre-restore safety snapshot exists and decrypts cleanly with the user's sync passphrase.
        let backups_dir = dir.path().join("sync-backups");
        let mut snapshot_files: Vec<PathBuf> = std::fs::read_dir(&backups_dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("before-merge-") && n.ends_with(".mailxbak"))
            })
            .collect();
        assert!(
            !snapshot_files.is_empty(),
            "restore_from_remote must write a pre-restore local safety snapshot"
        );
        snapshot_files.sort();
        let snap_bytes = std::fs::read(snapshot_files.last().unwrap()).unwrap();
        let preview_dir = TempDir::new().unwrap();
        let preview_svc = AccountService::open(preview_dir.path(), secrets).unwrap();
        let snap_preview = preview_backup_bytes(
            &preview_svc,
            &snap_bytes,
            VaultUnlock::Passphrase("restore-vault-pass"),
        )
        .unwrap();
        assert_eq!(
            snap_preview.source_kind,
            Some(E2eeDocumentSource::SafetySnapshot)
        );
        assert_eq!(
            snap_preview.remote_tag_count, 2,
            "safety snapshot must preserve both local tags from before the restore"
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn recovery_key_opens_a_locked_vault_and_resets_its_passphrase() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let stored: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stored_bg = stored.clone();
        let server_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let stored = stored_bg.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let header_str = String::from_utf8_lossy(&buf[..pos]);
                            for line in header_str.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = header_end else {
                        return;
                    };
                    let header_str = String::from_utf8_lossy(&buf[..end]);
                    let method = header_str
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().next())
                        .unwrap_or("");
                    let body = &buf[end..buf.len().min(end + content_len)];
                    match method {
                        "PUT" => {
                            *stored.lock().unwrap() = Some(body.to_vec());
                            let resp = format!(
                                "HTTP/1.1 201 Created\r\nETag: \"v-{}\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                body.len()
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                        "GET" => {
                            let data = stored.lock().unwrap().clone();
                            match data {
                                Some(bytes) => {
                                    let head = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"v-{}\"\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                                        bytes.len(),
                                        bytes.len()
                                    );
                                    let _ = sock.write_all(head.as_bytes()).await;
                                    let _ = sock.write_all(&bytes).await;
                                }
                                None => {
                                    let _ = sock
                                        .write_all(
                                            b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                        )
                                        .await;
                                }
                            }
                        }
                        _ => {
                            let _ = sock
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                )
                                .await;
                        }
                    }
                });
            }
        });

        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let core =
            crate::MailxCore::open(dir.path(), secrets.clone(), Handle::current(), noop_events)
                .unwrap();
        core.create_account(make_imap_account_request(
            "recovery@example.test",
            TlsMode::Implicit,
        ))
        .unwrap();
        core.e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::Webdav {
                    url: format!("http://{addr}/dav/"),
                    remote_path: "mailx/mailx-sync.v1.json".into(),
                    username: "alice".into(),
                    password: SecretUpdate::Replace {
                        value: SecretValue::new("dav-pass".into()),
                    },
                    allow_insecure_http: true,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        let init = core
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("vault-pass-old".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        assert!(matches!(init, E2eeSetupOrUnlockOutcome::Ready { .. }));

        // Viewing the phrase is gated by the passphrase itself.
        let denied = core
            .e2ee_sync()
            .recovery_key(E2eeRecoveryKeyRequest {
                passphrase: SecretValue::new("not-the-passphrase".into()),
            })
            .await
            .unwrap_err();
        assert_eq!(denied.code, ErrorCode::SyncPassphraseInvalid);

        let key = core
            .e2ee_sync()
            .recovery_key(E2eeRecoveryKeyRequest {
                passphrase: SecretValue::new("vault-pass-old".into()),
            })
            .await
            .unwrap();
        assert_eq!(key.words.len(), crypto::RECOVERY_WORD_COUNT);
        let phrase = key.words.join(" ");

        // Derived on demand: asking twice gives the same words, nothing is stored.
        let again = core
            .e2ee_sync()
            .recovery_key(E2eeRecoveryKeyRequest {
                passphrase: SecretValue::new("vault-pass-old".into()),
            })
            .await
            .unwrap();
        assert_eq!(again.words, key.words);

        // A well-formed phrase from another vault must not re-slot this one.
        let foreign = encode_recovery_key(&VaultDek::generate().unwrap());
        let rejected = core
            .e2ee_sync()
            .reset_passphrase(E2eeResetPassphraseRequest {
                recovery_key: SecretValue::new(foreign),
                new_passphrase: SecretValue::new("vault-pass-new".into()),
            })
            .await
            .unwrap_err();
        assert_eq!(rejected.code, ErrorCode::SyncRecoveryKeyInvalid);

        // Forgetting the passphrase: lock first, then reset from the phrase alone.
        core.e2ee_sync().lock().unwrap();
        let status = core
            .e2ee_sync()
            .reset_passphrase(E2eeResetPassphraseRequest {
                recovery_key: SecretValue::new(phrase.clone()),
                new_passphrase: SecretValue::new("vault-pass-new".into()),
            })
            .await
            .unwrap();
        assert_eq!(status.phase, E2eeSyncPhase::Idle);

        // The old passphrase no longer opens the vault; the new one does, and the
        // synced records survived because only the key slot was re-wrapped.
        core.e2ee_sync().lock().unwrap();
        let stale = core
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("vault-pass-old".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap_err();
        assert_eq!(stale.code, ErrorCode::SyncPassphraseInvalid);

        let reopened = core
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("vault-pass-new".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        assert!(matches!(reopened, E2eeSetupOrUnlockOutcome::Ready { .. }));
        assert_eq!(core.accounts_list().unwrap().len(), 1);

        // The phrase keeps working after a reset, as Cryptomator's does.
        let still_valid = core
            .e2ee_sync()
            .recovery_key(E2eeRecoveryKeyRequest {
                passphrase: SecretValue::new("vault-pass-new".into()),
            })
            .await
            .unwrap();
        assert_eq!(still_valid.words, key.words);

        // A device with local data that is not bound to this vault must not be
        // quietly rebound by the phrase: joining needs the merge preview.
        let other_dir = TempDir::new().unwrap();
        let other_core = crate::MailxCore::open(
            other_dir.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        )
        .unwrap();
        other_core
            .create_account(make_imap_account_request(
                "local-only@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        other_core
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::Webdav {
                    url: format!("http://{addr}/dav/"),
                    remote_path: "mailx/mailx-sync.v1.json".into(),
                    username: "alice".into(),
                    password: SecretUpdate::Replace {
                        value: SecretValue::new("dav-pass".into()),
                    },
                    allow_insecure_http: true,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        let mismatch = other_core
            .e2ee_sync()
            .reset_passphrase(E2eeResetPassphraseRequest {
                recovery_key: SecretValue::new(phrase.clone()),
                new_passphrase: SecretValue::new("other-pass".into()),
            })
            .await
            .unwrap_err();
        assert_eq!(mismatch.code, ErrorCode::SyncRecoveryKeyVaultMismatch);
        // The refused device stays locked and keeps its own data.
        assert_eq!(other_core.e2ee_sync().status().unwrap().vault_id, None);
        assert_eq!(other_core.accounts_list().unwrap().len(), 1);

        // Empty/whitespace recovery key must fail closed rather than falling back to passphrase mode.
        let blank_key_err = other_core
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("joined-via-recovery-pass".into()),
                recovery_key: Some(SecretValue::new("   ".into())),
                confirm_merge: None,
            })
            .await
            .unwrap_err();
        assert_eq!(blank_key_err.code, ErrorCode::SyncRecoveryKeyInvalid);

        // A valid 24-word recovery key from a different vault must fail MAC verification cleanly.
        let foreign_phrase = encode_recovery_key(&VaultDek::generate().unwrap());
        let foreign_key_err = other_core
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("joined-via-recovery-pass".into()),
                recovery_key: Some(SecretValue::new(foreign_phrase)),
                confirm_merge: None,
            })
            .await
            .unwrap_err();
        assert_eq!(foreign_key_err.code, ErrorCode::SyncRecoveryKeyInvalid);

        // Joining via `setup_or_unlock` with the recovery key returns a dry-run merge
        // preview first without rewriting the remote passphrase slot or local state.
        let preview_outcome = other_core
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("joined-via-recovery-pass".into()),
                recovery_key: Some(SecretValue::new(phrase.clone())),
                confirm_merge: None,
            })
            .await
            .unwrap();
        match preview_outcome {
            E2eeSetupOrUnlockOutcome::NeedsMergeConfirmation { preview } => {
                assert_eq!(preview.remote_account_count, 1);
            }
            other => panic!("expected merge preview, got {other:?}"),
        }
        assert_eq!(other_core.e2ee_sync().status().unwrap().vault_id, None);
        assert_eq!(other_core.accounts_list().unwrap().len(), 1);

        // Confirming the merge rewraps the remote slot, writes a local safety snapshot,
        // and merges both accounts without needing the forgotten passphrase.
        let joined = other_core
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("joined-via-recovery-pass".into()),
                recovery_key: Some(SecretValue::new(phrase.clone())),
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();
        match joined {
            E2eeSetupOrUnlockOutcome::Ready {
                status,
                created_new_vault,
                recovery_key,
            } => {
                assert_eq!(status.phase, E2eeSyncPhase::Idle);
                assert!(!created_new_vault);
                assert!(recovery_key.is_none());
            }
            other => panic!("expected ready outcome, got {other:?}"),
        }
        assert_eq!(other_core.accounts_list().unwrap().len(), 2);
        let snapshots: Vec<_> = std::fs::read_dir(other_dir.path().join("sync-backups"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("before-merge-"))
            })
            .collect();
        assert_eq!(snapshots.len(), 1, "expected pre-merge safety snapshot");

        // The old passphrase is now rejected and the new one unlocks on the first device.
        core.e2ee_sync().lock().unwrap();
        let old_rejected = core
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("vault-pass-new".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap_err();
        assert_eq!(old_rejected.code, ErrorCode::SyncPassphraseInvalid);
        let reopened_after_join = core
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("joined-via-recovery-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        assert!(matches!(
            reopened_after_join,
            E2eeSetupOrUnlockOutcome::Ready { .. }
        ));

        // Providing a recovery key against an empty remote fails closed with NotFound
        // instead of initializing a brand-new vault.
        *stored.lock().unwrap() = None;
        let empty_remote_dir = TempDir::new().unwrap();
        let empty_remote_core = crate::MailxCore::open(
            empty_remote_dir.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        )
        .unwrap();
        empty_remote_core
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::Webdav {
                    url: format!("http://{addr}/dav/"),
                    remote_path: "mailx/does-not-exist.v1.json".into(),
                    username: "alice".into(),
                    password: SecretUpdate::Replace {
                        value: SecretValue::new("dav-pass".into()),
                    },
                    allow_insecure_http: true,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        let empty_remote_err = empty_remote_core
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("new-pass-should-not-create".into()),
                recovery_key: Some(SecretValue::new(phrase)),
                confirm_merge: None,
            })
            .await
            .unwrap_err();
        assert_eq!(empty_remote_err.code, ErrorCode::NotFound);
        assert_eq!(
            empty_remote_core.e2ee_sync().status().unwrap().vault_id,
            None
        );
        assert!(stored.lock().unwrap().is_none());

        server_task.abort();
    }

    #[test]
    fn removing_resynced_account_with_prior_removal_receipt_succeeds() {
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let mut svc = AccountService::open(dir.path(), secrets).unwrap();

        let acct = svc
            .create(make_imap_account_request(
                "resync@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let exported = svc
            .storage()
            .export_synced_accounts()
            .unwrap()
            .into_iter()
            .find(|(p, _)| p.id == acct.id)
            .map(|(p, _)| p)
            .unwrap();

        // 1. Remove the account locally -> writes an `account_removals` receipt.
        svc.remove(crate::accounts::types::RemoveAccountRequest {
            account_id: acct.id.clone(),
            expected_revision: acct.revision,
            confirm_authoritative_destroy: false,
        })
        .unwrap();

        // 2. Re-apply the exact same account UUID via E2EE sync / backup -> clears stale receipt.
        svc.storage_mut()
            .apply_synced_account(&exported, "2026-12-10T02:00:00.000Z")
            .unwrap();
        let resynced = svc.get(&acct.id).unwrap();

        // Removing the re-applied account must succeed cleanly.
        svc.remove(crate::accounts::types::RemoveAccountRequest {
            account_id: resynced.id.clone(),
            expected_revision: resynced.revision,
            confirm_authoritative_destroy: false,
        })
        .unwrap();

        // 3. Also verify healing of a pre-existing database that already has BOTH a live
        //    `accounts` row and a stale `account_removals` row for the same UUID.
        svc.storage_mut()
            .apply_synced_account(&exported, "2026-12-10T02:01:00.000Z")
            .unwrap();
        svc.storage()
            .db
            .execute(
                "INSERT INTO account_removals(account_id, revision, draft_ids) VALUES (?1, 1, '[]')",
                [&acct.id],
            )
            .unwrap();
        let resynced2 = svc.get(&acct.id).unwrap();
        svc.remove(crate::accounts::types::RemoveAccountRequest {
            account_id: resynced2.id,
            expected_revision: resynced2.revision,
            confirm_authoritative_destroy: false,
        })
        .expect("removing an account with a pre-existing account_removals row must not fail with StorageUnavailable");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn audit_regressions_cover_credential_isolation_dangerous_trust_hmac_privacy_and_natural_key_dedup()
     {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // 1. Cross-provider SecretUpdate::Keep credential isolation + vault location tracking reset.
        {
            let dir = TempDir::new().unwrap();
            let secrets = Arc::new(MemorySecrets::default());
            let noop: Events = Arc::new(|_: &CoreEvent| {});
            let core = crate::MailxCore::open(dir.path(), secrets.clone(), Handle::current(), noop)
                .unwrap();

            core.e2ee_sync()
                .save_config(E2eeSyncConfigInput {
                    backend: Some(E2eeBackendConfigInput::Webdav {
                        url: "https://dav.example.test/".into(),
                        remote_path: "mailx/sync.json".into(),
                        username: "alice".into(),
                        password: SecretUpdate::Replace {
                            value: SecretValue::new("webdav-secret".into()),
                        },
                        allow_insecure_http: false,
                        trusted_certificate: None,
                    }),
                    categories: model::E2eeSyncCategories::default(),
                    auto_sync: false,
                    route: ServiceRoute::Direct,
                    route_password: SecretUpdate::Keep,
                })
                .unwrap();
            assert_eq!(
                secrets
                    .get(BACKEND_CREDENTIAL_SECRET)
                    .unwrap()
                    .as_ref()
                    .map(|s| s.expose_secret()),
                Some("webdav-secret")
            );
            {
                let sync_mgr = core.e2ee_sync();
                let service = sync_mgr.service.upgrade().unwrap();
                let svc = lock_service(&service);
                svc.storage()
                    .mark_e2ee_blob_remote_present("blob-1", "blob-1")
                    .unwrap();
                svc.storage()
                    .upsert_e2ee_sync_record(&crate::storage::e2ee_sync::E2eeSyncRecordRow {
                        record_key: "mail_tag:dummy".into(),
                        kind: record_kinds::MAIL_TAG.into(),
                        record_id: "dummy".into(),
                        hlc: "100-0000-dev".into(),
                        deleted: false,
                        deleted_at_ms: None,
                        dirty: true,
                        payload_hash: None,
                    })
                    .unwrap();
            }

            // Switching provider with Keep MUST clear old WebDAV password and reset tracking tables.
            core.e2ee_sync()
                .save_config(E2eeSyncConfigInput {
                    backend: Some(E2eeBackendConfigInput::GithubGist {
                        gist_id: "gist-1".into(),
                        filename: "mailx-sync.v1.json".into(),
                        api_url: String::new(),
                        token: SecretUpdate::Keep,
                        allow_insecure_http: false,
                        trusted_certificate: None,
                    }),
                    categories: model::E2eeSyncCategories::default(),
                    auto_sync: false,
                    route: ServiceRoute::Direct,
                    route_password: SecretUpdate::Keep,
                })
                .unwrap();
            assert!(
                secrets.get(BACKEND_CREDENTIAL_SECRET).unwrap().is_none(),
                "WebDAV password must not leak into GitHub Gist when SecretUpdate::Keep is used"
            );
            {
                let sync_mgr = core.e2ee_sync();
                let service = sync_mgr.service.upgrade().unwrap();
                let svc = lock_service(&service);
                assert!(!svc.storage().is_e2ee_blob_remote_present("blob-1").unwrap());
                assert!(svc.storage().list_e2ee_sync_records().unwrap().is_empty());
            }

            // Switching gist_id on same provider also resets tracking tables.
            core.e2ee_sync()
                .save_config(E2eeSyncConfigInput {
                    backend: Some(E2eeBackendConfigInput::GithubGist {
                        gist_id: "gist-1".into(),
                        filename: "mailx-sync.v1.json".into(),
                        api_url: String::new(),
                        token: SecretUpdate::Replace {
                            value: SecretValue::new("ghp_tok_1".into()),
                        },
                        allow_insecure_http: false,
                        trusted_certificate: None,
                    }),
                    categories: model::E2eeSyncCategories::default(),
                    auto_sync: false,
                    route: ServiceRoute::Direct,
                    route_password: SecretUpdate::Keep,
                })
                .unwrap();
            {
                let sync_mgr = core.e2ee_sync();
                let service = sync_mgr.service.upgrade().unwrap();
                let svc = lock_service(&service);
                svc.storage()
                    .mark_e2ee_blob_remote_present("blob-2", "blob-2")
                    .unwrap();
                svc.storage()
                    .upsert_e2ee_sync_record(&crate::storage::e2ee_sync::E2eeSyncRecordRow {
                        record_key: "mail_tag:dummy2".into(),
                        kind: record_kinds::MAIL_TAG.into(),
                        record_id: "dummy2".into(),
                        hlc: "200-0000-dev".into(),
                        deleted: false,
                        deleted_at_ms: None,
                        dirty: false,
                        payload_hash: None,
                    })
                    .unwrap();
            }
            let switched = core
                .e2ee_sync()
                .save_config(E2eeSyncConfigInput {
                    backend: Some(E2eeBackendConfigInput::GithubGist {
                        gist_id: "gist-2".into(),
                        filename: "mailx-sync.v1.json".into(),
                        api_url: String::new(),
                        token: SecretUpdate::Keep,
                        allow_insecure_http: false,
                        trusted_certificate: None,
                    }),
                    categories: model::E2eeSyncCategories::default(),
                    auto_sync: false,
                    route: ServiceRoute::Direct,
                    route_password: SecretUpdate::Keep,
                })
                .unwrap();
            assert_eq!(switched.phase, E2eeSyncPhase::Locked);
            {
                let sync_mgr = core.e2ee_sync();
                let service = sync_mgr.service.upgrade().unwrap();
                let svc = lock_service(&service);
                assert!(!svc.storage().is_e2ee_blob_remote_present("blob-2").unwrap());
                assert!(svc.storage().list_e2ee_sync_records().unwrap().is_empty());
            }
        }

        // 2. Unconfirmed plaintext account stays NeedsConfirmation across repeated syncs.
        {
            let src_dir = TempDir::new().unwrap();
            let dst_dir = TempDir::new().unwrap();
            let src_secrets = Arc::new(MemorySecrets::default());
            let dst_secrets = Arc::new(MemorySecrets::default());
            let mut src_svc = AccountService::open(src_dir.path(), src_secrets).unwrap();
            let mut dst_svc = AccountService::open(dst_dir.path(), dst_secrets).unwrap();

            let plain = src_svc
                .create(make_imap_account_request(
                    "plain-repeat@example.test",
                    TlsMode::Plaintext,
                ))
                .unwrap();
            let exported = src_svc
                .storage()
                .export_synced_accounts()
                .unwrap()
                .into_iter()
                .find(|(p, _)| p.id == plain.id)
                .map(|(p, _)| p)
                .unwrap();

            for ts in ["2026-12-10T03:00:00.000Z", "2026-12-10T03:01:00.000Z"] {
                dst_svc
                    .storage_mut()
                    .apply_synced_account(&exported, ts)
                    .unwrap();
                let acct = dst_svc.get(&plain.id).unwrap();
                match acct.authentication {
                    AccountAuthenticationSummary::Password(p) => {
                        assert_eq!(
                            p.imap.trust,
                            CredentialTrust::NeedsConfirmation,
                            "unconfirmed plaintext IMAP must stay NeedsConfirmation on repeated sync ({ts})"
                        );
                        assert_eq!(
                            p.smtp.trust,
                            CredentialTrust::NeedsConfirmation,
                            "unconfirmed plaintext SMTP must stay NeedsConfirmation on repeated sync ({ts})"
                        );
                    }
                    other => panic!("unexpected auth summary: {other:?}"),
                }
            }
        }

        // 3. Separate IMAP / SMTP passwords never swap across secret roundtrip.
        {
            let src_dir = TempDir::new().unwrap();
            let dst_dir = TempDir::new().unwrap();
            let src_secrets = Arc::new(MemorySecrets::default());
            let dst_secrets = Arc::new(MemorySecrets::default());
            let mut src_svc = AccountService::open(src_dir.path(), src_secrets.clone()).unwrap();
            let src_settings = SettingsStore::open(src_dir.path()).unwrap();
            let mut dst_svc = AccountService::open(dst_dir.path(), dst_secrets.clone()).unwrap();
            let dst_settings = SettingsStore::open(dst_dir.path()).unwrap();

            let mut req = make_imap_account_request("sep@example.test", TlsMode::Implicit);
            req.config.authentication = AuthenticationInput::Password {
                credentials: PasswordAuthenticationInput::Separate {
                    imap_password: SecretUpdate::Replace {
                        value: SecretValue::new("imap-only-pw".into()),
                    },
                    smtp_password: SecretUpdate::Replace {
                        value: SecretValue::new("smtp-only-pw".into()),
                    },
                },
            };
            let created = src_svc.create(req).unwrap();

            let bak = export_backup_bytes(
                &src_svc,
                &src_settings,
                &*src_secrets,
                "sep-pass",
                true,
                E2eeDocumentSource::ManualBackup,
                Some(KdfParams::generate_fast_for_test().unwrap()),
            )
            .unwrap();
            import_backup_bytes(
                &mut dst_svc,
                &dst_settings,
                &*dst_secrets,
                dst_dir.path(),
                &bak,
                VaultUnlock::Passphrase("sep-pass"),
                "sep-pass",
                E2eeMergeStrategy::Merge,
            )
            .unwrap();

            let (_, (imap_ref, smtp_ref, _)) = dst_svc
                .storage()
                .export_synced_accounts()
                .unwrap()
                .into_iter()
                .find(|(p, _)| p.id == created.id)
                .unwrap();
            let imap_pw = dst_secrets
                .get(imap_ref.as_deref().unwrap())
                .unwrap()
                .unwrap();
            let smtp_pw = dst_secrets
                .get(smtp_ref.as_deref().unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(imap_pw.expose_secret(), "imap-only-pw");
            assert_eq!(smtp_pw.expose_secret(), "smtp-only-pw");
        }

        // 4. Case-insensitive mail_tags dedup + invalid color guard + sender_identities natural-key dedup & alias SMTP retirement.
        {
            let dir = TempDir::new().unwrap();
            let secrets = Arc::new(MemorySecrets::default());
            let mut svc = AccountService::open(dir.path(), secrets).unwrap();

            // 4a. Tags
            let local_tag = svc
                .create_mail_tag(&crate::mail::CreateMailTagRequest {
                    name: "urgent".into(),
                    color: "#2563eb".into(),
                })
                .unwrap();
            let remote_tag_id = Uuid::new_v4().to_string();
            svc.storage_mut()
                .apply_synced_mail_tag(
                    &crate::storage::e2ee_sync::SyncedMailTagPayload {
                        id: remote_tag_id.clone(),
                        name: "URGENT".into(),
                        color: "#dc2626".into(),
                        sort_order: 2,
                    },
                    "2026-12-10T03:02:00.000Z",
                )
                .expect("case-insensitive duplicate mail_tag must merge cleanly");
            let tags = svc.list_mail_tags().unwrap();
            assert_eq!(tags.len(), 1);
            assert_eq!(tags[0].id, remote_tag_id);
            assert_ne!(tags[0].id, local_tag.id);
            assert_eq!(tags[0].color, "#dc2626");

            let bad_tag_err = svc
                .storage_mut()
                .apply_synced_mail_tag(
                    &crate::storage::e2ee_sync::SyncedMailTagPayload {
                        id: Uuid::new_v4().to_string(),
                        name: "BadColor".into(),
                        color: "not-a-color".into(),
                        sort_order: 3,
                    },
                    "2026-12-10T03:02:01.000Z",
                )
                .unwrap_err();
            assert_eq!(bad_tag_err.code, ErrorCode::SyncCorruptData);

            // 4b. Sender identities natural-key dedup & alias SMTP retirement
            let acct = svc
                .create(make_imap_account_request(
                    "owner@example.test",
                    TlsMode::Implicit,
                ))
                .unwrap();
            let profiles_before: i64 = svc
                .storage()
                .db
                .query_row(
                    "SELECT COUNT(*) FROM auth_profiles WHERE account_id = ?1",
                    [&acct.id],
                    |r| r.get(0),
                )
                .unwrap();
            let id_1 = Uuid::new_v4().to_string();
            let id_2 = Uuid::new_v4().to_string();
            svc.storage_mut()
                .apply_synced_identity(
                    &crate::storage::e2ee_sync::SyncedIdentityPayload {
                        id: id_1.clone(),
                        account_id: acct.id.clone(),
                        address: "Alias@Example.test".into(),
                        sender_name: Some("Alias One".into()),
                        reply_to: None,
                        bcc: vec![],
                        is_wildcard: false,
                        hidden: false,
                        is_default: false,
                        smtp: Some(ConnectionConfig {
                            host: "alias-smtp.example.test".into(),
                            port: 465,
                            tls: TlsMode::Implicit,
                            username: "alias@example.test".into(),
                            trusted_certificate: None,
                        }),
                        has_dangerous_connection: false,
                        certificate_pins_synced: true,
                    },
                    "2026-12-10T03:03:00.000Z",
                )
                .unwrap();
            svc.storage_mut()
                .apply_synced_identity(
                    &crate::storage::e2ee_sync::SyncedIdentityPayload {
                        id: id_2.clone(),
                        account_id: acct.id.clone(),
                        address: "alias@example.test".into(),
                        sender_name: Some("Alias Two".into()),
                        reply_to: None,
                        bcc: vec![],
                        is_wildcard: false,
                        hidden: false,
                        is_default: false,
                        smtp: Some(ConnectionConfig {
                            host: "alias-smtp.example.test".into(),
                            port: 465,
                            tls: TlsMode::Implicit,
                            username: "alias@example.test".into(),
                            trusted_certificate: None,
                        }),
                        has_dangerous_connection: false,
                        certificate_pins_synced: true,
                    },
                    "2026-12-10T03:03:05.000Z",
                )
                .expect("duplicate (account_id, lower(address)) identity must deduplicate cleanly");
            svc.storage_mut().delete_synced_identity(&id_2).unwrap();
            let profiles_after: i64 = svc
                .storage()
                .db
                .query_row(
                    "SELECT COUNT(*) FROM auth_profiles WHERE account_id = ?1",
                    [&acct.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(
                profiles_after, profiles_before,
                "retiring deleted alias identity SMTP must not leave orphan auth_profiles"
            );
        }

        // 5 & 6. End-to-end WebDAV sync: sender_rule 4-col roundtrip + HMAC privacy + tombstone deletion
        //        + clear_remote_secrets disables categories.secrets and writes secret tombstones.
        {
            let stored: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let stored_bg = stored.clone();
            let server_task = tokio::spawn(async move {
                while let Ok((mut sock, _)) = listener.accept().await {
                    let stored = stored_bg.clone();
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 8192];
                        let mut header_end = None;
                        let mut content_len = 0usize;
                        loop {
                            let n = sock.read(&mut tmp).await.unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            buf.extend_from_slice(&tmp[..n]);
                            if header_end.is_none()
                                && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                            {
                                header_end = Some(pos + 4);
                                let header_str = String::from_utf8_lossy(&buf[..pos]);
                                for line in header_str.lines() {
                                    if let Some((k, v)) = line.split_once(':')
                                        && k.eq_ignore_ascii_case("content-length")
                                    {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                            if let Some(end) = header_end
                                && buf.len() >= end + content_len
                            {
                                break;
                            }
                        }
                        let Some(end) = header_end else {
                            return;
                        };
                        let header_str = String::from_utf8_lossy(&buf[..end]);
                        let method = header_str
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().next())
                            .unwrap_or("");
                        let body = &buf[end..buf.len().min(end + content_len)];
                        match method {
                            "MKCOL" => {
                                let _ = sock
                                    .write_all(
                                        b"HTTP/1.1 201 Created\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                    )
                                    .await;
                            }
                            "PUT" => {
                                *stored.lock().unwrap() = Some(body.to_vec());
                                let resp = format!(
                                    "HTTP/1.1 201 Created\r\nETag: \"v-{}\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                    body.len()
                                );
                                let _ = sock.write_all(resp.as_bytes()).await;
                            }
                            "GET" => {
                                let data = stored.lock().unwrap().clone();
                                match data {
                                    Some(bytes) => {
                                        let head = format!(
                                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"v-{}\"\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                                            bytes.len(),
                                            bytes.len()
                                        );
                                        let _ = sock.write_all(head.as_bytes()).await;
                                        let _ = sock.write_all(&bytes).await;
                                    }
                                    None => {
                                        let _ = sock
                                            .write_all(
                                                b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                            )
                                            .await;
                                    }
                                }
                            }
                            _ => {
                                let _ = sock
                                    .write_all(
                                        b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                    )
                                    .await;
                            }
                        }
                    });
                }
            });

            let noop_events: Events = Arc::new(|_: &CoreEvent| {});
            let dir_a = TempDir::new().unwrap();
            let dir_b = TempDir::new().unwrap();
            let secrets_a = Arc::new(MemorySecrets::default());
            let secrets_b = Arc::new(MemorySecrets::default());
            let core_a = crate::MailxCore::open(
                dir_a.path(),
                secrets_a,
                Handle::current(),
                noop_events.clone(),
            )
            .unwrap();
            let core_b =
                crate::MailxCore::open(dir_b.path(), secrets_b, Handle::current(), noop_events)
                    .unwrap();

            core_a
                .create_account(make_imap_account_request(
                    "sec@example.test",
                    TlsMode::Implicit,
                ))
                .unwrap();
            let cats_with_secrets = model::E2eeSyncCategories {
                secrets: true,
                ..model::E2eeSyncCategories::default()
            };
            let make_cfg = |cats: model::E2eeSyncCategories| E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::Webdav {
                    url: format!("http://{addr}/dav/"),
                    remote_path: "mailx/mailx-sync.v1.json".into(),
                    username: "alice".into(),
                    password: SecretUpdate::Replace {
                        value: SecretValue::new("dav-pass".into()),
                    },
                    allow_insecure_http: true,
                    trusted_certificate: None,
                }),
                categories: cats,
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            };

            core_a
                .e2ee_sync()
                .save_config(make_cfg(cats_with_secrets.clone()))
                .unwrap();
            core_a
                .e2ee_sync()
                .setup_or_unlock(E2eeSetupOrUnlockRequest {
                    passphrase: SecretValue::new("audit-pass".into()),
                    recovery_key: None,
                    confirm_merge: None,
                })
                .await
                .unwrap();

            // Set 4-column sender rule (triggers notify_e2ee_dirty with raw email) and sync.
            core_a
                .set_sender_rule(
                    "private-vip@example.test",
                    crate::mail::SenderRuleState {
                        is_priority: false,
                        is_blocked: false,
                        category_override: Some(crate::mail::MailCategory::newsletters()),
                        show_in_main_list: true,
                    },
                )
                .unwrap();
            core_a.e2ee_sync().run_now().await.unwrap();

            // Inspect raw cloud JSON: raw sender email MUST NEVER appear in plaintext outer keys.
            let raw_doc = String::from_utf8(stored.lock().unwrap().clone().unwrap()).unwrap();
            assert!(
                !raw_doc
                    .to_ascii_lowercase()
                    .contains("private-vip@example.test"),
                "raw sender email must never leak into cloud SyncDocument JSON"
            );

            // Device B unlocks & pulls the 4-column sender rule.
            core_b
                .e2ee_sync()
                .save_config(make_cfg(model::E2eeSyncCategories::default()))
                .unwrap();
            core_b
                .e2ee_sync()
                .setup_or_unlock(E2eeSetupOrUnlockRequest {
                    passphrase: SecretValue::new("audit-pass".into()),
                    recovery_key: None,
                    confirm_merge: None,
                })
                .await
                .unwrap();
            let rules_b = core_b.list_sender_rules().unwrap();
            let synced_rule = rules_b
                .rules
                .iter()
                .find(|r| r.address == "private-vip@example.test")
                .expect("Device B must receive synced 4-column sender rule");
            assert_eq!(
                synced_rule.category_override,
                Some(crate::mail::MailCategory::newsletters())
            );
            assert!(synced_rule.show_in_main_list);

            // Delete sender rule on Device A -> tombstone syncs and removes it on Device B.
            core_a
                .set_sender_rule(
                    "private-vip@example.test",
                    crate::mail::SenderRuleState::default(),
                )
                .unwrap();
            core_a.e2ee_sync().run_now().await.unwrap();
            let raw_doc_after_del =
                String::from_utf8(stored.lock().unwrap().clone().unwrap()).unwrap();
            assert!(
                !raw_doc_after_del
                    .to_ascii_lowercase()
                    .contains("private-vip@example.test"),
                "raw sender email must never leak into cloud tombstone keys"
            );
            core_b.e2ee_sync().run_now().await.unwrap();
            let rules_b_after = core_b.list_sender_rules().unwrap();
            assert!(
                !rules_b_after
                    .rules
                    .iter()
                    .any(|r| r.address == "private-vip@example.test"),
                "Device B must delete sender rule when remote HMAC tombstone arrives"
            );

            // clear_remote_secrets disables categories.secrets and does not re-upload secrets on follow-up sync.
            let cleared = core_a.e2ee_sync().clear_remote_secrets().await.unwrap();
            assert!(
                !cleared.categories.secrets,
                "clear_remote_secrets must turn off categories.secrets locally"
            );
            core_a.e2ee_sync().run_now().await.unwrap();
            let doc_after_clear: SyncDocument =
                serde_json::from_slice(&stored.lock().unwrap().clone().unwrap()).unwrap();
            let active_secrets = doc_after_clear
                .records
                .values()
                .filter(|env| env.kind.starts_with("secret_") && !env.deleted)
                .count();
            assert_eq!(
                active_secrets, 0,
                "follow-up sync after clear_remote_secrets must not re-upload active secret records"
            );

            server_task.abort();
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn gh_cli_token_resolution_and_official_host_danger_gating_work_as_designed() {
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let noop: Events = Arc::new(|_: &CoreEvent| {});
        let core =
            crate::MailxCore::open(dir.path(), secrets.clone(), Handle::current(), noop).unwrap();

        // 1. Official managed hosts MUST reject allow_insecure_http and trusted_certificate.
        let fake_pin = Some("a".repeat(64));
        for bad_input in [
            E2eeBackendConfigInput::GithubGist {
                gist_id: String::new(),
                filename: "mailx-sync.v1.json".into(),
                api_url: "https://api.github.com".into(),
                token: SecretUpdate::Keep,
                allow_insecure_http: true,
                trusted_certificate: None,
            },
            E2eeBackendConfigInput::Gitee {
                gist_id: String::new(),
                filename: "mailx-sync.v1.json".into(),
                api_url: String::new(),
                token: SecretUpdate::Keep,
                allow_insecure_http: false,
                trusted_certificate: fake_pin.clone(),
            },
            E2eeBackendConfigInput::Gitea {
                server_url: "https://gitea.com".into(),
                repo: "alice/backup".into(),
                file_path: String::new(),
                token: SecretUpdate::Keep,
                allow_insecure_http: true,
                trusted_certificate: None,
            },
            E2eeBackendConfigInput::Gitlab {
                server_url: String::new(),
                repo: "alice/backup".into(),
                file_path: String::new(),
                token: SecretUpdate::Keep,
                allow_insecure_http: false,
                trusted_certificate: fake_pin.clone(),
            },
            E2eeBackendConfigInput::Cnb {
                server_url: "https://cnb.cool".into(),
                repo: "alice/backup".into(),
                file_path: String::new(),
                token: SecretUpdate::Keep,
                allow_insecure_http: true,
                trusted_certificate: None,
            },
        ] {
            let err = core
                .e2ee_sync()
                .save_config(E2eeSyncConfigInput {
                    backend: Some(bad_input),
                    categories: model::E2eeSyncCategories::default(),
                    auto_sync: false,
                    route: ServiceRoute::Direct,
                    route_password: SecretUpdate::Keep,
                })
                .unwrap_err();
            assert_eq!(err.code, ErrorCode::Validation);
        }

        // Custom self-hosted Gitea with HTTP or cert pin IS accepted.
        let saved_self_hosted = core
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::Gitea {
                    server_url: "https://git.internal.lan".into(),
                    repo: "alice/mailx-backup".into(),
                    file_path: "mailx/mailx-sync.v1.json".into(),
                    token: SecretUpdate::Replace {
                        value: SecretValue::new("gitea_pat".into()),
                    },
                    allow_insecure_http: false,
                    trusted_certificate: fake_pin,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        assert!(matches!(
            saved_self_hosted.backend,
            Some(E2eeBackendSummary::Gitea {
                trusted_certificate: Some(_),
                ..
            })
        ));

        // 2. Hostname mapping for `gh auth token --hostname <host>` + zero-stored-token resolution.
        assert_eq!(github_cli_hostname(""), "github.com");
        assert_eq!(github_cli_hostname("https://api.github.com"), "github.com");
        assert_eq!(
            github_cli_hostname("https://ghe.corp.test/api/v3"),
            "ghe.corp.test"
        );

        let requested_hosts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let hosts_bg = requested_hosts.clone();
        core.e2ee_sync()
            .set_github_cli_token_resolver(Arc::new(move |host| {
                hosts_bg.lock().unwrap().push(host.to_owned());
                Ok(SecretValue::new("gho_from_cli".into()))
            }));

        // Save GitHub Gist with empty token -> never stores a PAT in SecretStore.
        let status = core
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::GithubGist {
                    gist_id: String::new(),
                    filename: "mailx-sync.v1.json".into(),
                    api_url: String::new(),
                    token: SecretUpdate::Replace {
                        value: SecretValue::new(String::new()),
                    },
                    allow_insecure_http: false,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        assert!(secrets.get(BACKEND_CREDENTIAL_SECRET).unwrap().is_none());
        assert!(matches!(
            status.backend,
            Some(E2eeBackendSummary::GithubGist {
                credential_configured: false,
                ..
            })
        ));

        // Test connection with cleared token invokes `gh` CLI resolver for `github.com` (and GHE host).
        let _ = core
            .e2ee_sync()
            .test_connection(E2eeConnectionTestInput {
                backend: E2eeBackendConfigInput::GithubGist {
                    gist_id: String::new(),
                    filename: "mailx-sync.v1.json".into(),
                    api_url: String::new(),
                    token: SecretUpdate::Replace {
                        value: SecretValue::new(String::new()),
                    },
                    allow_insecure_http: false,
                    trusted_certificate: None,
                },
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .await
            .unwrap();
        let seen = requested_hosts.lock().unwrap().clone();
        assert_eq!(seen, vec!["github.com".to_owned()]);
    }

    #[test]
    fn stored_backend_normalizes_pasted_repo_and_gist_urls() {
        let (cnb, _) = CloudSyncManager::stored_backend_from_input(
            &E2eeBackendConfigInput::Cnb {
                server_url: "https://api.cnb.cool/".into(),
                repo: "https://cnb.cool/org/sub/mailx-vault.git".into(),
                file_path: String::new(),
                token: SecretUpdate::Keep,
                allow_insecure_http: false,
                trusted_certificate: None,
            },
            None,
        )
        .unwrap();
        assert!(matches!(
            cnb,
            StoredBackendConfig::Cnb {
                ref server_url,
                ref repo,
                ..
            } if server_url.is_empty() && repo == "org/sub/mailx-vault"
        ));

        let (gitlab, _) = CloudSyncManager::stored_backend_from_input(
            &E2eeBackendConfigInput::Gitlab {
                server_url: "https://git.corp.example/api/v4/".into(),
                repo: "https://git.corp.example/team/mailx-sync/-/tree/main".into(),
                file_path: String::new(),
                token: SecretUpdate::Keep,
                allow_insecure_http: false,
                trusted_certificate: None,
            },
            None,
        )
        .unwrap();
        assert!(matches!(
            gitlab,
            StoredBackendConfig::Gitlab {
                ref server_url,
                ref repo,
                ..
            } if server_url == "https://git.corp.example" && repo == "team/mailx-sync"
        ));

        let (gitee, _) = CloudSyncManager::stored_backend_from_input(
            &E2eeBackendConfigInput::Gitee {
                gist_id: "https://gitee.com/alice/codes/abc123def456?tab=1".into(),
                filename: String::new(),
                api_url: String::new(),
                token: SecretUpdate::Keep,
                allow_insecure_http: false,
                trusted_certificate: None,
            },
            None,
        )
        .unwrap();
        assert!(matches!(
            gitee,
            StoredBackendConfig::Gitee { ref gist_id, .. } if gist_id == "abc123def456"
        ));
    }

    async fn spawn_mock_webdav() -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        type StoredDoc = Arc<Mutex<Option<(u64, Vec<u8>)>>>;
        let stored: StoredDoc = Arc::new(Mutex::new(None));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let stored = stored.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let head = String::from_utf8_lossy(&buf[..pos]);
                            for line in head.lines().skip(1) {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let method = req.split_whitespace().next().unwrap_or("GET");
                    match method {
                        "PUT" => {
                            let body = header_end
                                .map(|e| buf[e..buf.len().min(e + content_len)].to_vec())
                                .unwrap_or_default();
                            let ver = {
                                let mut guard = stored.lock().unwrap();
                                let next = guard.as_ref().map(|(v, _)| v + 1).unwrap_or(1);
                                *guard = Some((next, body));
                                next
                            };
                            let head = format!(
                                "HTTP/1.1 201 Created\r\nETag: \"v{ver}\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                            );
                            let _ = sock.write_all(head.as_bytes()).await;
                        }
                        "GET" => {
                            let data = stored.lock().unwrap().clone();
                            match data {
                                Some((ver, bytes)) => {
                                    let head = format!(
                                        "HTTP/1.1 200 OK\r\nETag: \"v{ver}\"\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                                        bytes.len()
                                    );
                                    let _ = sock.write_all(head.as_bytes()).await;
                                    let _ = sock.write_all(&bytes).await;
                                }
                                None => {
                                    let _ = sock
                                        .write_all(
                                            b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                        )
                                        .await;
                                }
                            }
                        }
                        _ => {
                            let _ = sock
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                )
                                .await;
                        }
                    }
                });
            }
        });
        (addr, server_task)
    }

    #[tokio::test]
    async fn network_routes_category_gating_and_sync_route_lockout_protection() {
        use tokio::net::TcpListener;

        let (addr, server_task) = spawn_mock_webdav().await;

        let rejecting_proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_proxy_port = rejecting_proxy_listener.local_addr().unwrap().port();
        let rejecting_proxy_task = tokio::spawn(async move {
            while let Ok((sock, _)) = rejecting_proxy_listener.accept().await {
                drop(sock);
            }
        });

        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let dir_a = TempDir::new().unwrap();
        let secrets_a = Arc::new(MemorySecrets::default());
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            secrets_a.clone(),
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();
        let dir_b = TempDir::new().unwrap();
        let secrets_b = Arc::new(MemorySecrets::default());
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            secrets_b.clone(),
            Handle::current(),
            noop_events,
        )
        .unwrap();

        // Device A configures global custom proxy + password, translation/AI proxies, and an account with custom proxy + password.
        let mut req_a = make_imap_account_request("route-sync@example.test", TlsMode::Implicit);
        req_a.config.route = serde_json::from_value(serde_json::json!({
            "kind": "custom",
            "proxyKind": "socks5",
            "host": "127.0.0.1",
            "port": dead_proxy_port,
            "dns": "proxy",
            "imageProxyDns": true,
            "authentication": {
                "username": "acct-user",
                "password": { "action": "replace", "value": "acct-proxy-secret" }
            }
        }))
        .unwrap();
        core_a.create_account(req_a).unwrap();

        core_a
            .set_network_proxy_password(SecretValue::new("global-proxy-secret".into()))
            .unwrap();
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(crate::settings::SettingsPatch {
                network: Some(crate::settings::NetworkSettings {
                    route: crate::settings::DefaultNetworkRoute::Custom {
                        proxy_kind: crate::ProxyKind::Socks5,
                        host: "127.0.0.1".into(),
                        port: dead_proxy_port,
                        username: "net-user".into(),
                        image_proxy_dns: true,
                    },
                }),
                translation: Some(crate::settings::TranslationSettings {
                    route: ServiceRoute::Proxy {
                        proxy_kind: crate::ProxyKind::HttpConnect,
                        host: "10.0.0.3".into(),
                        port: 8080,
                        username: "tr-user".into(),
                    },
                    ..crate::settings::TranslationSettings::default()
                }),
                ..crate::settings::SettingsPatch::default()
            })
            .unwrap();
        core_a
            .set_translation_proxy_password(SecretValue::new("tr-proxy-secret".into()))
            .await
            .unwrap();
        core_a
            .e2ee_sync()
            .settings_store()
            .update_ai(|ai| {
                ai.route = ServiceRoute::Proxy {
                    proxy_kind: crate::ProxyKind::Socks5,
                    host: "10.0.0.4".into(),
                    port: 9090,
                    username: "ai-user".into(),
                };
                Ok(())
            })
            .unwrap();
        secrets_a
            .set(
                "mailx/ai/proxy-password",
                &SecretValue::new("ai-proxy-secret".into()),
            )
            .unwrap();

        // Device B starts with its own device-local global route (Direct) and its own sync route (Direct).
        core_b
            .e2ee_sync()
            .settings_store()
            .patch(crate::settings::SettingsPatch {
                network: Some(crate::settings::NetworkSettings {
                    route: crate::settings::DefaultNetworkRoute::Direct,
                }),
                ..crate::settings::SettingsPatch::default()
            })
            .unwrap();

        let webdav_backend = || {
            Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            })
        };

        // Phase 1: `network_routes: false` (default). Device A uploads with network_routes=false; Device B joins.
        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories {
                    network_routes: false,
                    secrets: false,
                    ..model::E2eeSyncCategories::default()
                },
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("sync-pass-1".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories {
                    network_routes: false,
                    secrets: false,
                    ..model::E2eeSyncCategories::default()
                },
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("sync-pass-1".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();

        // With network_routes=false, Device B keeps its local network/translation/AI routes,
        // and the synced account arrives with Inherit instead of Device A's custom proxy.
        let b_settings_1 = core_b.e2ee_sync().settings_store().get().unwrap().settings;
        assert_eq!(
            b_settings_1.network.route,
            crate::settings::DefaultNetworkRoute::Direct
        );
        assert_eq!(b_settings_1.translation.route, ServiceRoute::Inherit);
        assert_eq!(b_settings_1.ai.route, ServiceRoute::Inherit);
        let b_accounts_1 = core_b.accounts_list().unwrap();
        assert_eq!(b_accounts_1.len(), 1);
        assert_eq!(b_accounts_1[0].route, RouteConfig::Inherit);
        assert!(!core_b.network_proxy_password().unwrap().configured);
        assert_eq!(
            core_b.e2ee_sync().status().unwrap().route,
            ServiceRoute::Direct
        );

        // Phase 2: Enable `network_routes: true` (with `secrets: false`) on both devices,
        // then Device A updates its routes so Device A's edits have strictly newer HLCs.
        for core in [&core_a, &core_b] {
            core.e2ee_sync()
                .save_config(E2eeSyncConfigInput {
                    backend: webdav_backend(),
                    categories: model::E2eeSyncCategories {
                        network_routes: true,
                        secrets: false,
                        ..model::E2eeSyncCategories::default()
                    },
                    auto_sync: false,
                    route: ServiceRoute::Direct,
                    route_password: SecretUpdate::Keep,
                })
                .unwrap();
        }
        core_b.e2ee_sync().run_now().await.unwrap();

        // Now Device A saves its global/translation/AI/account routes and pushes.
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(crate::settings::SettingsPatch {
                network: Some(crate::settings::NetworkSettings {
                    route: crate::settings::DefaultNetworkRoute::Custom {
                        proxy_kind: crate::ProxyKind::Socks5,
                        host: "127.0.0.1".into(),
                        port: dead_proxy_port,
                        username: "net-user".into(),
                        image_proxy_dns: true,
                    },
                }),
                translation: Some(crate::settings::TranslationSettings {
                    route: ServiceRoute::Proxy {
                        proxy_kind: crate::ProxyKind::HttpConnect,
                        host: "10.0.0.3".into(),
                        port: 8080,
                        username: "tr-user".into(),
                    },
                    ..crate::settings::TranslationSettings::default()
                }),
                ..crate::settings::SettingsPatch::default()
            })
            .unwrap();
        core_a
            .e2ee_sync()
            .settings_store()
            .update_ai(|ai| {
                ai.route = ServiceRoute::Proxy {
                    proxy_kind: crate::ProxyKind::Socks5,
                    host: "10.0.0.4".into(),
                    port: 9090,
                    username: "ai-user".into(),
                };
                Ok(())
            })
            .unwrap();
        let acct_a = core_a.accounts_list().unwrap().remove(0);
        core_a
            .update_account_route(crate::UpdateAccountRouteRequest {
                account_id: acct_a.id,
                expected_revision: acct_a.revision,
                route: serde_json::from_value(serde_json::json!({
                    "kind": "custom",
                    "proxyKind": "socks5",
                    "host": "127.0.0.1",
                    "port": dead_proxy_port,
                    "dns": "proxy",
                    "imageProxyDns": true,
                    "authentication": {
                        "username": "acct-user",
                        "password": { "action": "keep" }
                    }
                }))
                .unwrap(),
            })
            .unwrap();
        core_a.e2ee_sync().run_now().await.unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();

        // Device B now receives global, translation, AI, and account routes,
        // WITHOUT proxy passwords (secrets=false), and WITHOUT overwriting its own sync transport route!
        let b_settings_2 = core_b.e2ee_sync().settings_store().get().unwrap().settings;
        assert!(matches!(
            b_settings_2.network.route,
            crate::settings::DefaultNetworkRoute::Custom { port, .. } if port == dead_proxy_port
        ));
        assert!(matches!(
            b_settings_2.translation.route,
            ServiceRoute::Proxy { port: 8080, .. }
        ));
        assert!(matches!(
            b_settings_2.ai.route,
            ServiceRoute::Proxy { port: 9090, .. }
        ));
        let b_accounts_2 = core_b.accounts_list().unwrap();
        assert!(matches!(
            b_accounts_2[0].route,
            RouteConfig::Custom { port, .. } if port == dead_proxy_port
        ));
        assert!(!core_b.network_proxy_password().unwrap().configured);
        assert!(
            !core_b
                .translation_proxy_password()
                .await
                .unwrap()
                .configured
        );
        assert!(secrets_b.get("mailx/ai/proxy-password").unwrap().is_none());
        assert_eq!(
            core_b.e2ee_sync().status().unwrap().route,
            ServiceRoute::Direct
        );

        // Phase 3: Enable `secrets: true` as well -> proxy passwords now sync, sync transport route STILL stays Direct.
        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories {
                    network_routes: true,
                    secrets: true,
                    ..model::E2eeSyncCategories::default()
                },
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a.e2ee_sync().run_now().await.unwrap();

        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories {
                    network_routes: true,
                    secrets: true,
                    ..model::E2eeSyncCategories::default()
                },
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();

        assert!(core_b.network_proxy_password().unwrap().configured);
        assert!(
            core_b
                .translation_proxy_password()
                .await
                .unwrap()
                .configured
        );
        assert!(secrets_b.get("mailx/ai/proxy-password").unwrap().is_some());
        assert_eq!(
            core_b.e2ee_sync().status().unwrap().route,
            ServiceRoute::Direct
        );

        // Verify test_connection with `ServiceRoute::Inherit` follows Device A's global custom proxy
        // (never silently falling back to direct or OS system proxy).
        let probe = core_a
            .e2ee_sync()
            .test_connection(E2eeConnectionTestInput {
                backend: webdav_backend().unwrap(),
                route: ServiceRoute::Inherit,
                route_password: SecretUpdate::Keep,
            })
            .await
            .unwrap();
        assert!(!probe.reachable);
        assert_eq!(
            probe.error.as_ref().map(|e| e.code),
            Some(ErrorCode::SyncProxy)
        );

        rejecting_proxy_task.abort();
        server_task.abort();
    }

    #[tokio::test]
    async fn e2ee_sync_merges_duplicate_contacts_on_cloud_and_converges_both_devices() {
        let (addr, server_task) = spawn_mock_webdav().await;
        let webdav_backend = || {
            Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            })
        };

        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let dir_a = TempDir::new().unwrap();
        let secrets_a = Arc::new(MemorySecrets::default());
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            secrets_a,
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();

        let dir_b = TempDir::new().unwrap();
        let secrets_b = Arc::new(MemorySecrets::default());
        let core_b =
            crate::MailxCore::open(dir_b.path(), secrets_b, Handle::current(), noop_events)
                .unwrap();

        let cats = model::E2eeSyncCategories {
            organize: true,
            ..model::E2eeSyncCategories::default()
        };
        for core in [&core_a, &core_b] {
            core.e2ee_sync()
                .save_config(E2eeSyncConfigInput {
                    backend: webdav_backend(),
                    categories: cats.clone(),
                    auto_sync: false,
                    route: ServiceRoute::Direct,
                    route_password: SecretUpdate::Keep,
                })
                .unwrap();
        }
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("correct horse battery staple".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("correct horse battery staple".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();

        // Both devices independently create a contact for the same email with
        // complementary fields before syncing.
        let contact_a = core_a
            .upsert_contact(crate::UpsertContactInput {
                id: None,
                display_name: "Alice A".into(),
                emails: vec![crate::ContactEmailInput {
                    address: "alice@example.test".into(),
                    label: "work".into(),
                    is_primary: true,
                }],
                company: "Acme".into(),
                title: String::new(),
                phone: String::new(),
                notes: String::new(),
                is_starred: false,
                group_ids: Vec::new(),
            })
            .unwrap();
        let contact_b = core_b
            .upsert_contact(crate::UpsertContactInput {
                id: None,
                display_name: "Alice B".into(),
                emails: vec![
                    crate::ContactEmailInput {
                        address: "alice@example.test".into(),
                        label: "work".into(),
                        is_primary: true,
                    },
                    crate::ContactEmailInput {
                        address: "alice.home@example.test".into(),
                        label: "personal".into(),
                        is_primary: false,
                    },
                ],
                company: String::new(),
                title: String::new(),
                phone: String::new(),
                notes: "Local note on B".into(),
                is_starred: true,
                group_ids: Vec::new(),
            })
            .unwrap();
        assert_ne!(contact_a.id, contact_b.id);

        // Device A pushes first; Device B syncs with Merge, collides on email,
        // merges A's company + B's notes/star/extra email, and tombstones the loser.
        core_a.e2ee_sync().run_now().await.unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();
        core_a.e2ee_sync().run_now().await.unwrap();

        let list_a = core_a.list_contacts().unwrap();
        let list_b = core_b.list_contacts().unwrap();
        assert_eq!(list_a.len(), 1);
        assert_eq!(list_b.len(), 1);
        assert_eq!(list_a[0].id, list_b[0].id);
        assert_eq!(list_a[0].company, "Acme");
        assert_eq!(list_a[0].notes, "Local note on B");
        assert!(list_a[0].is_starred);
        assert_eq!(list_a[0].emails.len(), 2);
        assert_eq!(list_b[0].company, "Acme");
        assert_eq!(list_b[0].notes, "Local note on B");

        server_task.abort();
    }

    #[test]
    fn trusted_certificate_pins_sync_across_devices_untrust_cleanly_and_keep_plaintext_guarded() {
        use crate::accounts::types::{
            AccountProfileInput, EwsBackend, EwsConnectionConfig, LeaveOnServerPolicy, Pop3Backend,
            Pop3Connection, UpdateConnectionRequest,
        };

        let pin_imap = "11".repeat(32);
        let pin_smtp = "22".repeat(32);
        let pin_pop3 = "33".repeat(32);
        let pin_pop3_smtp = "44".repeat(32);
        let pin_ews = "55".repeat(32);
        let pin_alias = "66".repeat(32);

        let src_dir = TempDir::new().unwrap();
        let dst_dir = TempDir::new().unwrap();
        let src_secrets = Arc::new(MemorySecrets::default());
        let dst_secrets = Arc::new(MemorySecrets::default());
        let mut src_svc = AccountService::open(src_dir.path(), src_secrets.clone()).unwrap();
        let src_settings = SettingsStore::open(src_dir.path()).unwrap();
        let mut dst_svc = AccountService::open(dst_dir.path(), dst_secrets.clone()).unwrap();
        let dst_settings = SettingsStore::open(dst_dir.path()).unwrap();

        // 1. Create IMAP/SMTP, POP3+SMTP, EWS, and alias SMTP with trusted certificates on Device A.
        let mut imap_req = make_imap_account_request("corp-imap@example.test", TlsMode::Implicit);
        if let MailConnection::ImapSmtp { imap, smtp } = &mut imap_req.config.connection {
            imap.trusted_certificate = Some(pin_imap.clone());
            smtp.trusted_certificate = Some(pin_smtp.clone());
        }
        let imap_acct = src_svc.create(imap_req).unwrap();

        let alias_id = Uuid::new_v4().to_string();
        src_svc
            .storage_mut()
            .apply_synced_identity(
                &crate::storage::e2ee_sync::SyncedIdentityPayload {
                    id: alias_id.clone(),
                    account_id: imap_acct.id.clone(),
                    address: "sales@example.test".into(),
                    sender_name: Some("Sales".into()),
                    reply_to: None,
                    bcc: vec![],
                    is_wildcard: false,
                    hidden: false,
                    is_default: false,
                    smtp: Some(ConnectionConfig {
                        host: "smtp-alias.example.test".into(),
                        port: 465,
                        tls: TlsMode::Implicit,
                        username: "sales@example.test".into(),
                        trusted_certificate: Some(pin_alias.clone()),
                    }),
                    has_dangerous_connection: false,
                    certificate_pins_synced: true,
                },
                "2026-12-24T00:00:00.000Z",
            )
            .unwrap();

        let pop3_acct = src_svc
            .create(CreateAccountRequest {
                request_id: Uuid::new_v4().to_string(),
                config: AccountConfigInput {
                    display_name: "Corp POP3".into(),
                    color: None,
                    sender_name: None,
                    use_provider_icon: true,
                    sync_window: None,
                    sync_interval: None,
                    offline_window: None,
                    email_address: "corp-pop3@example.test".into(),
                    provider_id: None,
                    connection: MailConnection::Pop3 {
                        backend: Pop3Backend::Pop3,
                        pop3: Pop3Connection {
                            host: "pop.corp.example.test".into(),
                            port: 995,
                            tls: TlsMode::Implicit,
                            username: "corp-pop3@example.test".into(),
                            trusted_certificate: Some(pin_pop3.clone()),
                            leave_on_server: LeaveOnServerPolicy::KeepForever,
                            leave_on_server_days: None,
                            delete_on_server_when_deleted_locally: false,
                            mark_history_read_on_first_sync: false,
                            initial_sync_completed_at: None,
                            supports_uidl: None,
                            supports_top: None,
                        },
                        smtp: Some(ConnectionConfig {
                            host: "smtp.corp.example.test".into(),
                            port: 465,
                            tls: TlsMode::Implicit,
                            username: "corp-pop3@example.test".into(),
                            trusted_certificate: Some(pin_pop3_smtp.clone()),
                        }),
                    },
                    authentication: AuthenticationInput::Password {
                        credentials: PasswordAuthenticationInput::Pop3 {
                            password: SecretUpdate::Replace {
                                value: SecretValue::new("pop3-pass".into()),
                            },
                            smtp_password: Some(SecretUpdate::Replace {
                                value: SecretValue::new("pop3-smtp-pass".into()),
                            }),
                        },
                    },
                    route: RouteInput::Inherit,
                },
            })
            .unwrap();

        let ews_acct = src_svc
            .create(CreateAccountRequest {
                request_id: Uuid::new_v4().to_string(),
                config: AccountConfigInput {
                    display_name: "Corp EWS".into(),
                    color: None,
                    sender_name: None,
                    use_provider_icon: true,
                    sync_window: None,
                    sync_interval: None,
                    offline_window: None,
                    email_address: "corp-ews@example.test".into(),
                    provider_id: None,
                    connection: MailConnection::Ews {
                        backend: EwsBackend::Ews,
                        ews: EwsConnectionConfig {
                            url: "https://ews.corp.example.test/EWS/Exchange.asmx".into(),
                            username: "corp-ews@example.test".into(),
                            trusted_certificate: Some(pin_ews.clone()),
                        },
                    },
                    authentication: AuthenticationInput::Password {
                        credentials: PasswordAuthenticationInput::Shared {
                            password: SecretUpdate::Replace {
                                value: SecretValue::new("ews-pass".into()),
                            },
                        },
                    },
                    route: RouteInput::Direct,
                },
            })
            .unwrap();

        // Sync/backup from Device A -> Device B (with secrets enabled).
        let bak = export_backup_bytes(
            &src_svc,
            &src_settings,
            &*src_secrets,
            "cert-sync-pass",
            true,
            E2eeDocumentSource::ManualBackup,
            Some(KdfParams::generate_fast_for_test().unwrap()),
        )
        .unwrap();
        let (outcome, _, _, _) = import_backup_bytes(
            &mut dst_svc,
            &dst_settings,
            &*dst_secrets,
            dst_dir.path(),
            &bak,
            VaultUnlock::Passphrase("cert-sync-pass"),
            "cert-sync-pass",
            E2eeMergeStrategy::Merge,
        )
        .unwrap();
        assert!(
            outcome.accounts_needing_security_confirmation.is_empty(),
            "encrypted pinned TLS accounts must not require re-confirmation: {:?}",
            outcome.accounts_needing_security_confirmation
        );

        let dst_imap = dst_svc.get(&imap_acct.id).unwrap();
        match &dst_imap.connection {
            MailConnection::ImapSmtp { imap, smtp } => {
                assert_eq!(imap.trusted_certificate.as_deref(), Some(pin_imap.as_str()));
                assert_eq!(smtp.trusted_certificate.as_deref(), Some(pin_smtp.as_str()));
            }
            other => panic!("unexpected IMAP connection: {other:?}"),
        }
        match &dst_imap.authentication {
            AccountAuthenticationSummary::Password(p) => {
                assert_eq!(p.imap.trust, CredentialTrust::Trusted);
                assert_eq!(p.smtp.trust, CredentialTrust::Trusted);
            }
            other => panic!("unexpected IMAP auth: {other:?}"),
        }

        let dst_pop3 = dst_svc.get(&pop3_acct.id).unwrap();
        match &dst_pop3.connection {
            MailConnection::Pop3 { pop3, smtp, .. } => {
                assert_eq!(pop3.trusted_certificate.as_deref(), Some(pin_pop3.as_str()));
                assert_eq!(
                    smtp.as_ref().and_then(|s| s.trusted_certificate.as_deref()),
                    Some(pin_pop3_smtp.as_str())
                );
            }
            other => panic!("unexpected POP3 connection: {other:?}"),
        }
        match &dst_pop3.authentication {
            AccountAuthenticationSummary::Pop3(p) => {
                assert_eq!(p.pop3.trust, CredentialTrust::Trusted);
                assert_eq!(p.smtp.as_ref().unwrap().trust, CredentialTrust::Trusted);
            }
            other => panic!("unexpected POP3 auth: {other:?}"),
        }

        let dst_ews = dst_svc.get(&ews_acct.id).unwrap();
        match &dst_ews.connection {
            MailConnection::Ews { ews, .. } => {
                assert_eq!(ews.trusted_certificate.as_deref(), Some(pin_ews.as_str()));
            }
            other => panic!("unexpected EWS connection: {other:?}"),
        }
        match &dst_ews.authentication {
            AccountAuthenticationSummary::EwsNtlm(e) => {
                assert_eq!(e.credential.trust, CredentialTrust::Trusted);
            }
            other => panic!("unexpected EWS auth: {other:?}"),
        }

        let (dst_alias_smtp, dst_alias_profile) =
            dst_svc.storage().alias_smtp(&alias_id).unwrap().unwrap();
        assert_eq!(
            dst_alias_smtp.trusted_certificate.as_deref(),
            Some(pin_alias.as_str())
        );
        assert_eq!(
            dst_alias_profile.trust(&crate::accounts::model::TrustEndpoint::mail(
                "smtp",
                &dst_alias_smtp
            )),
            CredentialTrust::Trusted
        );

        // 2. Device A modifies password & username and syncs to B, then B edits profile and syncs back to A.
        let updated_src_imap = src_svc
            .update_connection(UpdateConnectionRequest {
                account_id: imap_acct.id.clone(),
                expected_revision: imap_acct.revision,
                connection: ConnectionInput {
                    email_address: "corp-imap@example.test".into(),
                    provider_id: None,
                    connection: MailConnection::ImapSmtp {
                        imap: ConnectionConfig {
                            host: "imap.example.test".into(),
                            port: 993,
                            tls: TlsMode::Implicit,
                            username: "corp-login-renamed".into(),
                            trusted_certificate: Some(pin_imap.clone()),
                        },
                        smtp: ConnectionConfig {
                            host: "smtp.example.test".into(),
                            port: 465,
                            tls: TlsMode::Implicit,
                            username: "corp-login-renamed".into(),
                            trusted_certificate: Some(pin_smtp.clone()),
                        },
                    },
                    authentication: AuthenticationInput::Password {
                        credentials: PasswordAuthenticationInput::Shared {
                            password: SecretUpdate::Replace {
                                value: SecretValue::new("rotated-password".into()),
                            },
                        },
                    },
                    route: RouteInput::Direct,
                },
                confirm_authoritative_destroy: false,
                local_folder_source_policy: Default::default(),
            })
            .unwrap();
        let exported_after_edit = src_svc
            .storage()
            .export_synced_accounts()
            .unwrap()
            .into_iter()
            .find(|(p, _)| p.id == updated_src_imap.id)
            .map(|(p, _)| p)
            .unwrap();
        assert!(exported_after_edit.certificate_pins_synced);
        assert!(!exported_after_edit.has_dangerous_connection);
        dst_svc
            .storage_mut()
            .apply_synced_account(&exported_after_edit, "2026-12-24T00:05:00.000Z")
            .unwrap();
        let dst_after_edit = dst_svc.get(&imap_acct.id).unwrap();
        match &dst_after_edit.connection {
            MailConnection::ImapSmtp { imap, smtp } => {
                assert_eq!(imap.username, "corp-login-renamed");
                assert_eq!(imap.trusted_certificate.as_deref(), Some(pin_imap.as_str()));
                assert_eq!(smtp.trusted_certificate.as_deref(), Some(pin_smtp.as_str()));
            }
            other => panic!("unexpected connection: {other:?}"),
        }
        match &dst_after_edit.authentication {
            AccountAuthenticationSummary::Password(p) => {
                assert_eq!(p.imap.trust, CredentialTrust::Trusted);
                assert_eq!(p.smtp.trust, CredentialTrust::Trusted);
            }
            other => panic!("unexpected auth: {other:?}"),
        }

        // Sync back from Device B -> Device A after B edits display name: pins stay intact on A.
        dst_svc
            .update_profile(crate::accounts::types::UpdateProfileRequest {
                account_id: imap_acct.id.clone(),
                profile: AccountProfileInput {
                    display_name: "Renamed on B".into(),
                    color: None,
                    sender_name: None,
                    use_provider_icon: true,
                    sync_window: None,
                    sync_interval: None,
                    offline_window: None,
                },
            })
            .unwrap();
        let exported_from_b = dst_svc
            .storage()
            .export_synced_accounts()
            .unwrap()
            .into_iter()
            .find(|(p, _)| p.id == imap_acct.id)
            .map(|(p, _)| p)
            .unwrap();
        src_svc
            .storage_mut()
            .apply_synced_account(&exported_from_b, "2026-12-24T00:06:00.000Z")
            .unwrap();
        let src_roundtripped = src_svc.get(&imap_acct.id).unwrap();
        assert_eq!(src_roundtripped.display_name, "Renamed on B");
        match &src_roundtripped.connection {
            MailConnection::ImapSmtp { imap, smtp } => {
                assert_eq!(imap.trusted_certificate.as_deref(), Some(pin_imap.as_str()));
                assert_eq!(smtp.trusted_certificate.as_deref(), Some(pin_smtp.as_str()));
            }
            other => panic!("unexpected connection: {other:?}"),
        }

        // 3. Explicit untrust on Device A (`certificate_pins_synced = true`) clears only that pin on B.
        let mut untrusted_payload = exported_after_edit.clone();
        if let MailConnection::ImapSmtp { imap, .. } = &mut untrusted_payload.connection {
            imap.trusted_certificate = None;
        }
        dst_svc
            .storage_mut()
            .apply_synced_account(&untrusted_payload, "2026-12-24T00:07:00.000Z")
            .unwrap();
        let dst_after_untrust = dst_svc.get(&imap_acct.id).unwrap();
        match &dst_after_untrust.connection {
            MailConnection::ImapSmtp { imap, smtp } => {
                assert_eq!(imap.trusted_certificate, None);
                assert_eq!(smtp.trusted_certificate.as_deref(), Some(pin_smtp.as_str()));
            }
            other => panic!("unexpected connection: {other:?}"),
        }

        // 4. Legacy payload (`certificate_pins_synced = false`, stripped pins, `has_dangerous_connection = true`):
        //    preserves local pins per (host, port, tls) across username edits, single-protocol port changes,
        //    and POP3 runtime probe/timestamp differences.
        // Restore IMAP pin on B first, then apply a legacy payload changing username + SMTP port.
        dst_svc
            .storage_mut()
            .apply_synced_account(&exported_after_edit, "2026-12-24T00:08:00.000Z")
            .unwrap();
        let mut legacy_imap = exported_after_edit.clone();
        legacy_imap.certificate_pins_synced = false;
        legacy_imap.has_dangerous_connection = true;
        if let MailConnection::ImapSmtp { imap, smtp } = &mut legacy_imap.connection {
            imap.username = "legacy-user".into();
            imap.trusted_certificate = None;
            smtp.port = 587;
            smtp.tls = TlsMode::StartTls;
            smtp.trusted_certificate = None;
        }
        dst_svc
            .storage_mut()
            .apply_synced_account(&legacy_imap, "2026-12-24T00:09:00.000Z")
            .unwrap();
        let dst_legacy_imap = dst_svc.get(&imap_acct.id).unwrap();
        match &dst_legacy_imap.connection {
            MailConnection::ImapSmtp { imap, smtp } => {
                assert_eq!(
                    imap.trusted_certificate.as_deref(),
                    Some(pin_imap.as_str()),
                    "unchanged IMAP (host, port, tls) must keep local pin across legacy username/SMTP edit"
                );
                assert_eq!(
                    smtp.trusted_certificate, None,
                    "changed SMTP port/tls must drop its old pin"
                );
            }
            other => panic!("unexpected connection: {other:?}"),
        }
        match &dst_legacy_imap.authentication {
            AccountAuthenticationSummary::Password(p) => {
                assert_eq!(p.imap.trust, CredentialTrust::Trusted);
                assert_eq!(p.smtp.trust, CredentialTrust::Trusted);
            }
            other => panic!("unexpected auth: {other:?}"),
        }

        // POP3 payload_hash convergence: even when Device A and Device B have different
        // local `initial_sync_completed_at` / `supports_uidl` / `supports_top` values,
        // both devices export byte-identical `SyncedAccountPayload` records (preventing loops).
        src_svc
            .storage()
            .db
            .execute(
                "UPDATE pop3_connections SET initial_sync_completed_at = '2026-12-23T08:00:00Z', supports_uidl = 0, supports_top = 1 WHERE account_id = ?1",
                [&pop3_acct.id],
            )
            .unwrap();
        dst_svc
            .storage()
            .db
            .execute(
                "UPDATE pop3_connections SET initial_sync_completed_at = '2026-12-23T11:00:00Z', supports_uidl = 1, supports_top = 0 WHERE account_id = ?1",
                [&pop3_acct.id],
            )
            .unwrap();
        let src_pop3_exported = src_svc
            .storage()
            .export_synced_accounts()
            .unwrap()
            .into_iter()
            .find(|(p, _)| p.id == pop3_acct.id)
            .map(|(p, _)| p)
            .unwrap();
        let dst_pop3_exported = dst_svc
            .storage()
            .export_synced_accounts()
            .unwrap()
            .into_iter()
            .find(|(p, _)| p.id == pop3_acct.id)
            .map(|(p, _)| p)
            .unwrap();
        assert_eq!(
            serde_json::to_vec(&src_pop3_exported).unwrap(),
            serde_json::to_vec(&dst_pop3_exported).unwrap(),
            "POP3 runtime probe/timestamp fields must not cause cross-device payload_hash drift"
        );

        // POP3 legacy payload with different `initial_sync_completed_at` / `supports_uidl` keeps both pins.
        let mut legacy_pop3 = src_pop3_exported;
        legacy_pop3.certificate_pins_synced = false;
        legacy_pop3.has_dangerous_connection = true;
        if let MailConnection::Pop3 { pop3, smtp, .. } = &mut legacy_pop3.connection {
            pop3.initial_sync_completed_at = Some("2026-12-24T09:00:00Z".into());
            pop3.supports_uidl = Some(false);
            pop3.username = "renamed-pop3".into();
            pop3.trusted_certificate = None;
            if let Some(s) = smtp.as_mut() {
                s.trusted_certificate = None;
            }
        }
        dst_svc
            .storage_mut()
            .apply_synced_account(&legacy_pop3, "2026-12-24T00:10:00.000Z")
            .unwrap();
        let dst_legacy_pop3 = dst_svc.get(&pop3_acct.id).unwrap();
        match &dst_legacy_pop3.connection {
            MailConnection::Pop3 { pop3, smtp, .. } => {
                assert_eq!(pop3.trusted_certificate.as_deref(), Some(pin_pop3.as_str()));
                assert_eq!(
                    smtp.as_ref().and_then(|s| s.trusted_certificate.as_deref()),
                    Some(pin_pop3_smtp.as_str())
                );
            }
            other => panic!("unexpected POP3 connection: {other:?}"),
        }

        // Legacy alias SMTP payload changing username keeps its pin.
        dst_svc
            .storage_mut()
            .apply_synced_identity(
                &crate::storage::e2ee_sync::SyncedIdentityPayload {
                    id: alias_id.clone(),
                    account_id: imap_acct.id.clone(),
                    address: "sales@example.test".into(),
                    sender_name: Some("Sales Updated".into()),
                    reply_to: None,
                    bcc: vec![],
                    is_wildcard: false,
                    hidden: false,
                    is_default: false,
                    smtp: Some(ConnectionConfig {
                        host: "SMTP-ALIAS.EXAMPLE.TEST".into(),
                        port: 465,
                        tls: TlsMode::Implicit,
                        username: "renamed-sales".into(),
                        trusted_certificate: None,
                    }),
                    has_dangerous_connection: true,
                    certificate_pins_synced: false,
                },
                "2026-12-24T00:11:00.000Z",
            )
            .unwrap();
        let (dst_alias_after_legacy, _) = dst_svc.storage().alias_smtp(&alias_id).unwrap().unwrap();
        assert_eq!(
            dst_alias_after_legacy.trusted_certificate.as_deref(),
            Some(pin_alias.as_str())
        );

        // 5. Security sanitization: invalid hex, plaintext, http:// EWS, and OAuth pins are stripped;
        //    plaintext endpoints still require local confirmation.
        let mut bad_pins = exported_after_edit.clone();
        if let MailConnection::ImapSmtp { imap, smtp } = &mut bad_pins.connection {
            imap.trusted_certificate = Some("NOT-A-VALID-HEX-PIN".into());
            smtp.tls = TlsMode::Plaintext;
            smtp.trusted_certificate = Some(pin_smtp.clone());
        }
        dst_svc
            .storage_mut()
            .apply_synced_account(&bad_pins, "2026-12-24T00:12:00.000Z")
            .unwrap();
        let dst_bad = dst_svc.get(&imap_acct.id).unwrap();
        match &dst_bad.connection {
            MailConnection::ImapSmtp { imap, smtp } => {
                assert_eq!(imap.trusted_certificate, None);
                assert_eq!(smtp.trusted_certificate, None);
            }
            other => panic!("unexpected connection: {other:?}"),
        }
        match &dst_bad.authentication {
            AccountAuthenticationSummary::Password(p) => {
                assert_eq!(p.imap.trust, CredentialTrust::Trusted);
                assert_eq!(p.smtp.trust, CredentialTrust::NeedsConfirmation);
            }
            other => panic!("unexpected auth: {other:?}"),
        }
        let (_, _, needing_security) = dst_svc
            .storage()
            .account_attention_lists(&*dst_secrets, false)
            .unwrap();
        assert!(
            needing_security
                .iter()
                .any(|n| n == "Acct corp-imap@example.test"),
            "plaintext SMTP endpoint must stay in accounts_needing_security_confirmation: {needing_security:?}"
        );

        // Plaintext `http://` EWS and unnormalized leading-whitespace `" https://..."` EWS
        // must strip any pin (never tripping SQLite CHECK) and `http://` must require confirmation.
        let mut ews_exported = src_svc
            .storage()
            .export_synced_accounts()
            .unwrap()
            .into_iter()
            .find(|(p, _)| p.id == ews_acct.id)
            .map(|(p, _)| p)
            .unwrap();
        if let MailConnection::Ews { ews, .. } = &mut ews_exported.connection {
            ews.url = " https://ews.corp.example.test/EWS/Exchange.asmx".into();
            ews.trusted_certificate = Some(pin_ews.clone());
        }
        dst_svc
            .storage_mut()
            .apply_synced_account(&ews_exported, "2026-12-24T00:12:30.000Z")
            .expect("leading-whitespace EWS URL must strip pin instead of tripping SQLite CHECK");
        match &dst_svc.get(&ews_acct.id).unwrap().connection {
            MailConnection::Ews { ews, .. } => assert_eq!(ews.trusted_certificate, None),
            other => panic!("unexpected EWS connection: {other:?}"),
        }
        if let MailConnection::Ews { ews, .. } = &mut ews_exported.connection {
            ews.url = "http://ews.corp.example.test/EWS/Exchange.asmx".into();
            ews.trusted_certificate = Some(pin_ews.clone());
        }
        dst_svc
            .storage_mut()
            .apply_synced_account(&ews_exported, "2026-12-24T00:12:45.000Z")
            .unwrap();
        let dst_http_ews = dst_svc.get(&ews_acct.id).unwrap();
        match &dst_http_ews.connection {
            MailConnection::Ews { ews, .. } => assert_eq!(ews.trusted_certificate, None),
            other => panic!("unexpected EWS connection: {other:?}"),
        }
        match &dst_http_ews.authentication {
            AccountAuthenticationSummary::EwsNtlm(e) => {
                assert_eq!(e.credential.trust, CredentialTrust::NeedsConfirmation);
            }
            other => panic!("unexpected EWS auth: {other:?}"),
        }

        // OAuth account payload attempting to inject a pin must have it stripped.
        let mut oauth_with_pin = exported_after_edit.clone();
        oauth_with_pin.id = Uuid::new_v4().to_string();
        oauth_with_pin.email_address = "oauth-pin@example.test".into();
        oauth_with_pin.oauth_binding = Some(crate::auth::GrantBinding {
            provider_id: "gmail".into(),
            issuer: "https://accounts.google.com".into(),
            client_registration_id: "gmail-byo".into(),
            client_id: "123456.apps.googleusercontent.com".into(),
            subject: "sub-123".into(),
            mailbox: "oauth-pin@example.test".into(),
            grant_id: Uuid::new_v4().to_string(),
            generation: 1,
            resource: None,
            scopes: vec!["https://mail.google.com/".into()],
        });
        dst_svc
            .storage_mut()
            .apply_synced_account(&oauth_with_pin, "2026-12-24T00:13:00.000Z")
            .unwrap();
        let dst_oauth = dst_svc.get(&oauth_with_pin.id).unwrap();
        match &dst_oauth.connection {
            MailConnection::ImapSmtp { imap, smtp } => {
                assert_eq!(imap.trusted_certificate, None);
                assert_eq!(smtp.trusted_certificate, None);
            }
            other => panic!("unexpected OAuth connection: {other:?}"),
        }
    }

    #[test]
    fn signature_reply_binding_sync_round_trip_covers_global_account_and_identity() {
        let src_dir = TempDir::new().unwrap();
        let dst_dir = TempDir::new().unwrap();
        let mut src_svc =
            AccountService::open(src_dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let mut dst_svc =
            AccountService::open(dst_dir.path(), Arc::new(MemorySecrets::default())).unwrap();

        let acct = src_svc
            .create(make_imap_account_request(
                "sync-sig@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let sig_state = src_svc
            .save_signature(crate::SaveSignatureRequest {
                id: None,
                name: "Brief".into(),
                body_html: "<p>Brief</p>".into(),
                editor_mode: None,
                staged_images: vec![],
            })
            .unwrap();
        let sig_id = sig_state.signatures[0].id.clone();

        src_svc
            .set_default_signature(crate::SetDefaultSignatureRequest {
                reply_selection: Some(crate::GlobalReplySignatureMode::Specific {
                    signature_id: sig_id.clone(),
                }),
                ..Default::default()
            })
            .unwrap();
        src_svc
            .set_account_default_signature(crate::SetAccountSignatureRequest {
                account_id: acct.id.clone(),
                selection: None,
                reply_selection: Some(crate::AccountReplySignatureMode::None),
            })
            .unwrap();
        let src_idents = src_svc
            .identity_save(
                serde_json::from_value(serde_json::json!({
                    "accountId": acct.id,
                    "address": "alias@example.test",
                    "replySignature": { "mode": "specific", "signatureId": sig_id },
                }))
                .unwrap(),
            )
            .unwrap();
        let alias_id = src_idents
            .iter()
            .find(|i| !i.is_primary)
            .unwrap()
            .id
            .clone()
            .unwrap();

        // Replicate account, identity, signature, then reply bindings into dst_svc.
        let now = "2026-12-24T12:00:00.000Z";
        for (a, _) in src_svc.storage().export_synced_accounts().unwrap() {
            dst_svc.storage_mut().apply_synced_account(&a, now).unwrap();
        }
        for (i, _) in src_svc.storage().export_synced_identities().unwrap() {
            dst_svc
                .storage_mut()
                .apply_synced_identity(&i, now)
                .unwrap();
        }
        for s in src_svc.storage().export_synced_signatures().unwrap() {
            dst_svc
                .storage_mut()
                .apply_synced_signature(&s, now)
                .unwrap();
        }
        let bindings = src_svc
            .storage()
            .export_synced_reply_signature_bindings()
            .unwrap();
        assert_eq!(bindings.len(), 3);
        for b in &bindings {
            dst_svc
                .storage()
                .apply_synced_reply_signature_binding(b)
                .unwrap();
        }

        let dst_sigs = dst_svc.signatures_state().unwrap();
        assert_eq!(
            dst_sigs.reply_default,
            crate::GlobalReplySignatureMode::Specific {
                signature_id: sig_id.clone(),
            }
        );
        assert_eq!(dst_sigs.account_reply_defaults.len(), 1);
        assert_eq!(
            dst_sigs.account_reply_defaults[0].selection,
            crate::AccountReplySignatureMode::None
        );
        let dst_alias = dst_svc
            .identities_list()
            .unwrap()
            .into_iter()
            .find(|i| i.id.as_deref() == Some(alias_id.as_str()))
            .unwrap();
        assert_eq!(
            dst_alias.reply_signature,
            crate::IdentityReplySignature::Specific {
                signature_id: sig_id,
            }
        );

        // Delete all 3 scopes and confirm fallback to defaults.
        for b in &bindings {
            dst_svc
                .storage()
                .delete_synced_reply_signature_binding(&b.scope, &b.target_id)
                .unwrap();
        }
        let after_del = dst_svc.signatures_state().unwrap();
        assert_eq!(
            after_del.reply_default,
            crate::GlobalReplySignatureMode::FollowNew
        );
        assert!(after_del.account_reply_defaults.is_empty());
        let dst_alias_after = dst_svc
            .identities_list()
            .unwrap()
            .into_iter()
            .find(|i| i.id.as_deref() == Some(alias_id.as_str()))
            .unwrap();
        assert_eq!(
            dst_alias_after.reply_signature,
            crate::IdentityReplySignature::Auto
        );
    }

    #[test]
    fn e2ee_sync_roundtrip_custom_and_builtin_mail_categories() {
        let src_dir = TempDir::new().unwrap();
        let dst_dir = TempDir::new().unwrap();
        let mut src_svc =
            AccountService::open(src_dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let mut dst_svc =
            AccountService::open(dst_dir.path(), Arc::new(MemorySecrets::default())).unwrap();

        let created = src_svc
            .create_mail_category(&crate::mail::CreateMailCategoryRequest {
                name: "Research".into(),
                icon: crate::mail::CategoryIcon::Academic,
                color: "#7c3aed".into(),
                fold_in_focused: Some(false),
                mute_notifications: Some(true),
                auto_rule: Some(crate::mail::CategoryAutoRule {
                    senders_and_domains: vec!["@edu.cn".into()],
                    subject_keywords: vec!["conference".into()],
                    account_ids: vec![],
                }),
                apply_to_existing: Some(false),
            })
            .unwrap();
        src_svc
            .update_mail_category(&crate::mail::UpdateMailCategoryRequest {
                id: crate::mail::MailCategory::newsletters(),
                name: None,
                icon: None,
                color: Some("#0891b2".into()),
                enabled: Some(false),
                fold_in_focused: None,
                mute_notifications: Some(true),
                auto_rule: None,
                apply_to_existing: Some(false),
            })
            .unwrap();

        // Only custom categories and customized built-ins are exported (unmodified defaults are skipped).
        let exported = src_svc.storage().export_synced_mail_categories().unwrap();
        assert_eq!(exported.len(), 2);
        let now = "2026-12-26T12:00:00.000Z";
        for item in &exported {
            dst_svc
                .storage_mut()
                .apply_synced_mail_category(item, now)
                .unwrap();
        }

        let dst_cats = dst_svc
            .list_mail_categories(&crate::mail::ListMailCategoriesRequest::default())
            .unwrap();
        let dst_research = dst_cats.iter().find(|c| c.id == created.id).unwrap();
        assert_eq!(dst_research.name, "Research");
        assert_eq!(dst_research.icon, crate::mail::CategoryIcon::Academic);
        assert_eq!(dst_research.color, "#7c3aed");
        assert!(!dst_research.fold_in_focused);
        assert!(dst_research.mute_notifications);
        assert_eq!(
            dst_research.auto_rule.as_ref().unwrap().senders_and_domains,
            vec!["@edu.cn".to_owned()]
        );

        let dst_news = dst_cats
            .iter()
            .find(|c| c.id == crate::mail::MailCategory::newsletters())
            .unwrap();
        assert!(!dst_news.enabled);
        assert!(dst_news.mute_notifications);
        assert_eq!(dst_news.color, "#0891b2");

        // Tombstone deletion removes custom category cleanly and resets built-in back to defaults.
        dst_svc
            .storage_mut()
            .delete_synced_mail_category(&created.id.0)
            .unwrap();
        dst_svc
            .storage_mut()
            .delete_synced_mail_category("newsletters")
            .unwrap();
        let after_delete = dst_svc
            .list_mail_categories(&crate::mail::ListMailCategoriesRequest::default())
            .unwrap();
        assert!(after_delete.iter().all(|c| c.id != created.id));
        let restored_news = after_delete
            .iter()
            .find(|c| c.id == crate::mail::MailCategory::newsletters())
            .unwrap();
        assert!(restored_news.enabled);
        assert!(!restored_news.mute_notifications);
        assert_eq!(restored_news.color, "#16a34a");
        assert!(restored_news.name.is_empty());
    }

    fn seed_tag_owner(svc: &AccountService, account: &str, header: &str) {
        let db = &svc.storage().db;
        db.execute("INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at)
            SELECT 'folder',id,mailbox_source_id,'INBOX','Inbox','inbox',1,'[]',1,1,'' FROM accounts WHERE id=?1",[account]).unwrap();
        db.execute("INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,message_id_header,
            subject,from_address,to_addresses,cc_addresses,reply_to_addresses,received_at,is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
            SELECT 'delivery',id,mailbox_source_id,'folder',1,1,?2,'Test','test@example.test','[]','[]','[]','',0,0,'[]',0,'present','' FROM accounts WHERE id=?1",
            rusqlite::params![account,header]).unwrap();
    }

    #[test]
    fn e2ee_sync_roundtrip_message_tag_bindings_and_tombstone() {
        let src_dir = TempDir::new().unwrap();
        let dst_dir = TempDir::new().unwrap();
        let mut src_svc =
            AccountService::open(src_dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let mut dst_svc =
            AccountService::open(dst_dir.path(), Arc::new(MemorySecrets::default())).unwrap();

        let src_account = src_svc
            .create(make_imap_account_request(
                "sync-tags@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let now = "2026-12-26T12:00:00.000Z";
        for (acct, _) in src_svc.storage().export_synced_accounts().unwrap() {
            dst_svc
                .storage_mut()
                .apply_synced_account(&acct, now)
                .unwrap();
        }

        let tag_a = src_svc
            .create_mail_tag(&crate::mail::CreateMailTagRequest {
                name: "Urgent".into(),
                color: "#dc2626".into(),
            })
            .unwrap();
        let tag_b = src_svc
            .create_mail_tag(&crate::mail::CreateMailTagRequest {
                name: "Finance".into(),
                color: "#2563eb".into(),
            })
            .unwrap();
        for tag in src_svc.storage().export_synced_mail_tags().unwrap() {
            dst_svc
                .storage_mut()
                .apply_synced_mail_tag(&tag, now)
                .unwrap();
        }

        // Seed message_tags row with a portable 'm:<Message-ID>' archive_key on src.
        let src_mb_src = src_account.mailbox_source_id.clone();
        src_svc
            .storage()
            .db
            .execute(
                "INSERT INTO message_tags(account_id, mailbox_source_id, archive_key, tag_id, created_at)
                 VALUES (?1, ?2, 'm:msg-sync-1@example.com', ?3, ?4),
                        (?1, ?2, 'm:msg-sync-1@example.com', ?5, ?4)",
                rusqlite::params![src_account.id, src_mb_src, tag_a.id, now, tag_b.id],
            )
            .unwrap();

        assert!(
            src_svc
                .storage()
                .export_synced_message_tags()
                .unwrap()
                .is_empty()
        );
        for svc in [&src_svc, &dst_svc] {
            seed_tag_owner(svc, &src_account.id, "msg-sync-1@example.com");
        }
        let exported = src_svc.storage().export_synced_message_tags().unwrap();
        assert_eq!(exported.len(), 1);
        assert_eq!(exported[0].account_id, src_account.id);
        assert_eq!(exported[0].message_id, "msg-sync-1@example.com");
        assert_eq!(exported[0].tag_ids.len(), 2);

        // Apply on dst before message arrives; binding persists and exports back identically.
        dst_svc
            .storage_mut()
            .apply_synced_message_tag(&exported[0], now)
            .unwrap();
        let dst_exported = dst_svc.storage().export_synced_message_tags().unwrap();
        assert_eq!(dst_exported, exported);

        // Tombstone deletes the binding cleanly.
        dst_svc
            .storage()
            .delete_synced_message_tag(&src_account.id, "msg-sync-1@example.com")
            .unwrap();
        assert!(
            dst_svc
                .storage()
                .export_synced_message_tags()
                .unwrap()
                .is_empty()
        );

        // Partial missing tag defers (NotFound) instead of silently narrowing;
        // once that tag is recorded as tombstoned, remaining tags apply cleanly.
        let missing_tag_id = uuid::Uuid::new_v4().to_string();
        let partial_payload = crate::storage::e2ee_sync::SyncedMessageTagPayload {
            account_id: src_account.id.clone(),
            message_id: "msg-sync-1@example.com".to_owned(),
            tag_ids: vec![tag_a.id.clone(), missing_tag_id.clone()],
        };
        let err = dst_svc
            .storage_mut()
            .apply_synced_message_tag(&partial_payload, now)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::NotFound);

        dst_svc
            .storage()
            .upsert_e2ee_sync_record(&crate::storage::e2ee_sync::E2eeSyncRecordRow {
                record_key: format!("mail_tag:{missing_tag_id}"),
                kind: record_kinds::MAIL_TAG.to_owned(),
                record_id: missing_tag_id.clone(),
                hlc: "1-0-dev".to_owned(),
                deleted: true,
                deleted_at_ms: Some(1),
                dirty: false,
                payload_hash: None,
            })
            .unwrap();
        dst_svc
            .storage_mut()
            .apply_synced_message_tag(&partial_payload, now)
            .unwrap();
        let after_partial = dst_svc.storage().export_synced_message_tags().unwrap();
        assert_eq!(after_partial.len(), 1);
        assert_eq!(after_partial[0].tag_ids, vec![tag_a.id.clone()]);
    }

    #[test]
    fn backup_prefer_local_preserves_message_tags_across_deduped_account_ids() {
        let src_dir = TempDir::new().unwrap();
        let dst_dir = TempDir::new().unwrap();
        let src_secrets = Arc::new(MemorySecrets::default());
        let dst_secrets = Arc::new(MemorySecrets::default());
        let mut src_svc = AccountService::open(src_dir.path(), src_secrets.clone()).unwrap();
        let mut dst_svc = AccountService::open(dst_dir.path(), dst_secrets.clone()).unwrap();
        let src_settings = SettingsStore::open(src_dir.path()).unwrap();
        let dst_settings = SettingsStore::open(dst_dir.path()).unwrap();

        let src_acct = src_svc
            .create(make_imap_account_request(
                "prefer-local-tags@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let dst_acct = dst_svc
            .create(make_imap_account_request(
                "prefer-local-tags@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        assert_ne!(src_acct.id, dst_acct.id);
        seed_tag_owner(&src_svc, &src_acct.id, "shared-msg@example.test");
        seed_tag_owner(&dst_svc, &dst_acct.id, "shared-msg@example.test");

        let src_tag = src_svc
            .create_mail_tag(&crate::mail::CreateMailTagRequest {
                name: "BackupTag".into(),
                color: "#2563eb".into(),
            })
            .unwrap();
        let dst_tag = dst_svc
            .create_mail_tag(&crate::mail::CreateMailTagRequest {
                name: "LocalTag".into(),
                color: "#16a34a".into(),
            })
            .unwrap();

        let now = "2026-12-26T12:00:00.000Z";
        src_svc
            .storage()
            .db
            .execute(
                "INSERT INTO message_tags(account_id, mailbox_source_id, archive_key, tag_id, created_at)
                 VALUES (?1, ?2, 'm:shared-msg@example.test', ?3, ?4)",
                rusqlite::params![src_acct.id, src_acct.mailbox_source_id, src_tag.id, now],
            )
            .unwrap();
        dst_svc
            .storage()
            .db
            .execute(
                "INSERT INTO message_tags(account_id, mailbox_source_id, archive_key, tag_id, created_at)
                 VALUES (?1, ?2, 'm:shared-msg@example.test', ?3, ?4)",
                rusqlite::params![dst_acct.id, dst_acct.mailbox_source_id, dst_tag.id, now],
            )
            .unwrap();

        let bak = export_backup_bytes(
            &src_svc,
            &src_settings,
            &*src_secrets,
            "prefer-local-pass",
            false,
            E2eeDocumentSource::ManualBackup,
            Some(KdfParams::generate_fast_for_test().unwrap()),
        )
        .unwrap();

        let _ = import_backup_bytes(
            &mut dst_svc,
            &dst_settings,
            &*dst_secrets,
            dst_dir.path(),
            &bak,
            VaultUnlock::Passphrase("prefer-local-pass"),
            "prefer-local-pass",
            E2eeMergeStrategy::PreferLocal,
        )
        .unwrap();

        let dst_bindings = dst_svc.storage().export_synced_message_tags().unwrap();
        assert_eq!(dst_bindings.len(), 1);
        assert_eq!(dst_bindings[0].account_id, dst_acct.id);
        assert_eq!(dst_bindings[0].tag_ids, vec![dst_tag.id]);
    }

    #[tokio::test]
    async fn offline_cache_category_gating_and_backup_roundtrip() {
        let (addr, server_task) = spawn_mock_webdav().await;
        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let dir_a = TempDir::new().unwrap();
        let secrets_a = Arc::new(MemorySecrets::default());
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            secrets_a.clone(),
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();
        let dir_b = TempDir::new().unwrap();
        let secrets_b = Arc::new(MemorySecrets::default());
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            secrets_b.clone(),
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();

        // Device A configures global offline_window = Days90 and account offline_window = Some(All).
        let mut req_a = make_imap_account_request("offline-sync@example.test", TlsMode::Implicit);
        req_a.config.offline_window = Some(crate::settings::OfflineWindow::All);
        let acct_a = core_a.create_account(req_a).unwrap();
        assert_eq!(
            acct_a.offline_window,
            Some(crate::settings::OfflineWindow::All)
        );
        let patch_a = crate::settings::SettingsPatch {
            mail: Some(crate::settings::MailSettings {
                offline_window: crate::settings::OfflineWindow::Days90,
                ..Default::default()
            }),
            ..Default::default()
        };
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(patch_a.clone())
            .unwrap();
        core_a.notify_settings_patch_dirty(&patch_a);

        let webdav_backend = || {
            Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            })
        };

        // Phase 1: Device A enables offline_cache=true and uploads; Device B joins with default offline_cache=false.
        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories {
                    offline_cache: true,
                    ..model::E2eeSyncCategories::default()
                },
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("offline-pass-1".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        // Device B starts with local global offline_window = Days7 and default offline_cache = false.
        let patch_b1 = crate::settings::SettingsPatch {
            mail: Some(crate::settings::MailSettings {
                offline_window: crate::settings::OfflineWindow::Days7,
                ..Default::default()
            }),
            ..Default::default()
        };
        core_b
            .e2ee_sync()
            .settings_store()
            .patch(patch_b1.clone())
            .unwrap();
        core_b.notify_settings_patch_dirty(&patch_b1);
        assert!(!model::E2eeSyncCategories::default().offline_cache);
        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("offline-pass-1".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();

        // Device B must NOT adopt Device A's offline_window while offline_cache=false.
        assert_eq!(
            core_b
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .mail
                .offline_window,
            crate::settings::OfflineWindow::Days7
        );
        let b_accts = core_b.accounts_list().unwrap();
        assert_eq!(b_accts.len(), 1);
        assert_eq!(b_accts[0].offline_window, None);

        // Device B sets its own local per-account offline_window = Some(Off), edits displayName &
        // sync_window (other PREF_MAIL field), and syncs while offline_cache=false.
        // This must NOT clobber remote `pref_offline` or `account_offline`.
        let b_acct = &b_accts[0];
        core_b
            .update_account_profile(crate::accounts::types::UpdateProfileRequest {
                account_id: b_acct.id.clone(),
                profile: crate::accounts::types::AccountProfileInput {
                    display_name: "Renamed on B".into(),
                    color: b_acct.color.clone(),
                    sender_name: b_acct.sender_name.clone(),
                    use_provider_icon: b_acct.use_provider_icon,
                    sync_window: b_acct.sync_window,
                    sync_interval: b_acct.sync_interval,
                    offline_window: Some(crate::settings::OfflineWindow::Off),
                },
            })
            .unwrap();
        let mut b_mail = core_b
            .e2ee_sync()
            .settings_store()
            .get()
            .unwrap()
            .settings
            .mail;
        b_mail.sync_window = crate::settings::SyncWindow::Days30;
        let patch_b2 = crate::settings::SettingsPatch {
            mail: Some(b_mail),
            ..Default::default()
        };
        core_b
            .e2ee_sync()
            .settings_store()
            .patch(patch_b2.clone())
            .unwrap();
        core_b.notify_settings_patch_dirty(&patch_b2);
        core_b.e2ee_sync().run_now().await.unwrap();

        // Device A syncs and receives Device B's rename + sync_window without losing its offline settings.
        core_a.e2ee_sync().run_now().await.unwrap();
        assert_eq!(
            core_a
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .mail
                .offline_window,
            crate::settings::OfflineWindow::Days90
        );
        assert_eq!(
            core_a
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .mail
                .sync_window,
            crate::settings::SyncWindow::Days30
        );
        let a_after = core_a.accounts_list().unwrap();
        assert_eq!(a_after[0].display_name, "Renamed on B");
        assert_eq!(
            a_after[0].offline_window,
            Some(crate::settings::OfflineWindow::All)
        );

        // Phase 2: Device B enables offline_cache=true and runs run_now() (without remote changing).
        // Because save_config clears last_remote_etag on false->true category flip, Device B
        // fetches the remote vault immediately and pulls Device A's global & per-account offline windows.
        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories {
                    offline_cache: true,
                    ..model::E2eeSyncCategories::default()
                },
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();
        assert_eq!(
            core_b
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .mail
                .offline_window,
            crate::settings::OfflineWindow::Days90
        );
        let b_after = core_b.accounts_list().unwrap();
        assert_eq!(
            b_after[0].offline_window,
            Some(crate::settings::OfflineWindow::All)
        );

        // Once offline_cache=true is active and tracked, a subsequent edit on Device B
        // wins by HLC and propagates back to Device A.
        let b_tracked = &b_after[0];
        core_b
            .update_account_profile(crate::accounts::types::UpdateProfileRequest {
                account_id: b_tracked.id.clone(),
                profile: crate::accounts::types::AccountProfileInput {
                    display_name: b_tracked.display_name.clone(),
                    color: b_tracked.color.clone(),
                    sender_name: b_tracked.sender_name.clone(),
                    use_provider_icon: b_tracked.use_provider_icon,
                    sync_window: b_tracked.sync_window,
                    sync_interval: b_tracked.sync_interval,
                    offline_window: Some(crate::settings::OfflineWindow::Days30),
                },
            })
            .unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();
        core_a.e2ee_sync().run_now().await.unwrap();
        assert_eq!(
            core_a.accounts_list().unwrap()[0].offline_window,
            Some(crate::settings::OfflineWindow::Days30)
        );

        // Phase 3: Local `.mailxbak` backup preserves global & per-account offline windows.
        let bak = {
            let service = core_a.e2ee_sync().upgrade_service().unwrap();
            let svc = lock_service(&service);
            export_backup_bytes(
                &svc,
                &core_a.e2ee_sync().settings_store(),
                &*secrets_a,
                "bak-offline-pass",
                false,
                E2eeDocumentSource::ManualBackup,
                Some(KdfParams::generate_fast_for_test().unwrap()),
            )
            .unwrap()
        };
        let dir_c = TempDir::new().unwrap();
        let secrets_c = Arc::new(MemorySecrets::default());
        let mut svc_c = AccountService::open(dir_c.path(), secrets_c.clone()).unwrap();
        let settings_c = SettingsStore::open(dir_c.path()).unwrap();
        import_backup_bytes(
            &mut svc_c,
            &settings_c,
            &*secrets_c,
            dir_c.path(),
            &bak,
            VaultUnlock::Passphrase("bak-offline-pass"),
            "bak-offline-pass",
            E2eeMergeStrategy::Merge,
        )
        .unwrap();
        assert_eq!(
            settings_c.get().unwrap().settings.mail.offline_window,
            crate::settings::OfflineWindow::Days90
        );
        let c_accts = svc_c.list().unwrap();
        assert_eq!(c_accts.len(), 1);
        assert_eq!(
            c_accts[0].offline_window,
            Some(crate::settings::OfflineWindow::Days30)
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn offline_cache_legacy_pref_mail_restore_and_unrelated_mail_patch() {
        let (addr, server_task) = spawn_mock_webdav().await;
        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let webdav_backend = || {
            Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            })
        };
        let cats_on = model::E2eeSyncCategories {
            offline_cache: true,
            ..model::E2eeSyncCategories::default()
        };

        let dir_a = TempDir::new().unwrap();
        let secrets_a = Arc::new(MemorySecrets::default());
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            secrets_a.clone(),
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();
        let dir_b = TempDir::new().unwrap();
        let secrets_b = Arc::new(MemorySecrets::default());
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            secrets_b.clone(),
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();

        // Setup synced vault on A & B with offline_cache=true and one account (no per-account override).
        core_a
            .create_account(make_imap_account_request(
                "offline-review@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let patch_a1 = crate::settings::SettingsPatch {
            mail: Some(crate::settings::MailSettings {
                offline_window: crate::settings::OfflineWindow::Days90,
                ..Default::default()
            }),
            ..Default::default()
        };
        let (_, prev_a1, _) = core_a
            .e2ee_sync()
            .settings_store()
            .patch_with_previous_security_and_mail(patch_a1.clone())
            .unwrap();
        core_a.notify_settings_patch_dirty_with_previous_mail(&patch_a1, Some(&prev_a1));

        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: cats_on.clone(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("review-pass-1".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: cats_on.clone(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("review-pass-1".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();
        assert_eq!(
            core_b
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .mail
                .offline_window,
            crate::settings::OfflineWindow::Days90
        );

        // 1. Unrelated MailSettings edit on Device B must NOT clobber Device A's newer offline_window.
        let mut a_mail = core_a
            .e2ee_sync()
            .settings_store()
            .get()
            .unwrap()
            .settings
            .mail;
        a_mail.offline_window = crate::settings::OfflineWindow::Year1;
        let patch_a2 = crate::settings::SettingsPatch {
            mail: Some(a_mail),
            ..Default::default()
        };
        let (_, prev_a2, _) = core_a
            .e2ee_sync()
            .settings_store()
            .patch_with_previous_security_and_mail(patch_a2.clone())
            .unwrap();
        core_a.notify_settings_patch_dirty_with_previous_mail(&patch_a2, Some(&prev_a2));
        core_a.e2ee_sync().run_now().await.unwrap();

        // Advance time slightly so if Device B erroneously dirtied PREF_OFFLINE, it would beat Device A.
        tokio::time::sleep(Duration::from_millis(5)).await;
        let mut b_mail = core_b
            .e2ee_sync()
            .settings_store()
            .get()
            .unwrap()
            .settings
            .mail;
        b_mail.sync_window = crate::settings::SyncWindow::Days30;
        let patch_b = crate::settings::SettingsPatch {
            mail: Some(b_mail),
            ..Default::default()
        };
        let (_, prev_b, _) = core_b
            .e2ee_sync()
            .settings_store()
            .patch_with_previous_security_and_mail(patch_b.clone())
            .unwrap();
        core_b.notify_settings_patch_dirty_with_previous_mail(&patch_b, Some(&prev_b));
        core_b.e2ee_sync().run_now().await.unwrap();
        assert_eq!(
            core_b
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .mail
                .offline_window,
            crate::settings::OfflineWindow::Year1
        );
        core_a.e2ee_sync().run_now().await.unwrap();
        assert_eq!(
            core_a
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .mail
                .offline_window,
            crate::settings::OfflineWindow::Year1
        );
        assert_eq!(
            core_a
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .mail
                .sync_window,
            crate::settings::SyncWindow::Days30
        );

        // 2. restore_from_remote clears local account offline_window overrides absent from remote vault.
        let b_acct = core_b.accounts_list().unwrap()[0].clone();
        core_b
            .update_account_profile(crate::accounts::types::UpdateProfileRequest {
                account_id: b_acct.id.clone(),
                profile: crate::accounts::types::AccountProfileInput {
                    display_name: b_acct.display_name,
                    color: b_acct.color,
                    sender_name: b_acct.sender_name,
                    use_provider_icon: b_acct.use_provider_icon,
                    sync_window: b_acct.sync_window,
                    sync_interval: b_acct.sync_interval,
                    offline_window: Some(crate::settings::OfflineWindow::Off),
                },
            })
            .unwrap();
        assert_eq!(
            core_b.accounts_list().unwrap()[0].offline_window,
            Some(crate::settings::OfflineWindow::Off)
        );
        core_b.e2ee_sync().restore_from_remote().await.unwrap();
        assert_eq!(core_b.accounts_list().unwrap()[0].offline_window, None);

        // 3. Legacy vault containing only `pref_mail` (`offlineWindow: "days90"`) and no `pref_offline`:
        //    joining with `offline_cache: true` adopts `Days90` AND publishes `pref_offline = Days90`.
        let (addr_legacy, legacy_server) = spawn_mock_webdav().await;
        let legacy_backend = || {
            Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr_legacy}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            })
        };
        let legacy_vault_id = Uuid::new_v4().to_string();
        let legacy_dek = VaultDek::generate().unwrap();
        let kdf = KdfParams::generate_fast_for_test().unwrap();
        let slot = crypto::wrap_dek_with_passphrase(
            &legacy_vault_id,
            SUPPORTED_FORMAT_VERSION,
            "slot-passphrase-1",
            "legacy-pass-1",
            &legacy_dek,
            kdf,
        )
        .unwrap();
        let legacy_mail = crate::settings::MailSettings {
            offline_window: crate::settings::OfflineWindow::Days90,
            ..Default::default()
        };
        let legacy_hlc =
            HlcTimestamp::tick(&HlcTimestamp::zero(), now_utc_ms(), "dev_legacy").encode();
        let legacy_plain = serde_json::to_vec(&legacy_mail).unwrap();
        let (nonce_b64, ciphertext_b64) = crypto::encrypt_record(
            &legacy_dek,
            &legacy_vault_id,
            "pref_mail:singleton",
            record_kinds::PREF_MAIL,
            "singleton",
            &legacy_hlc,
            false,
            1,
            &legacy_plain,
        )
        .unwrap();
        let mut legacy_records = BTreeMap::new();
        legacy_records.insert(
            "pref_mail:singleton".to_owned(),
            model::SyncRecordEnvelope {
                kind: record_kinds::PREF_MAIL.to_owned(),
                id: "singleton".to_owned(),
                schema_version: 1,
                hlc: legacy_hlc,
                deleted: false,
                deleted_at_ms: None,
                nonce_b64,
                ciphertext_b64,
            },
        );
        let legacy_doc = finalize_document(
            &legacy_dek,
            legacy_vault_id,
            HlcTimestamp::zero().encode(),
            Some(now_utc_ms()),
            now_utc_ms(),
            "dev_legacy".into(),
            E2eeDocumentSource::CloudSync,
            vec![slot],
            legacy_records,
            BTreeMap::new(),
        )
        .unwrap();
        let legacy_url = format!("http://{addr_legacy}/dav/");
        let legacy_transport = WebDavTransport::new(
            &legacy_url,
            "mailx/mailx-sync.v1.json",
            "alice".into(),
            Some(SecretValue::new("dav-pass".into())),
            crate::net::NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        legacy_transport
            .put_document(
                serde_json::to_vec(&legacy_doc).unwrap(),
                PutCondition::CreateNew,
            )
            .await
            .unwrap();

        let dir_c = TempDir::new().unwrap();
        let secrets_c = Arc::new(MemorySecrets::default());
        let core_c = crate::MailxCore::open(
            dir_c.path(),
            secrets_c,
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();
        core_c
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: legacy_backend(),
                categories: cats_on.clone(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_c
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("legacy-pass-1".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();
        assert_eq!(
            core_c
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .mail
                .offline_window,
            crate::settings::OfflineWindow::Days90
        );

        // Device D joins after Device C and verifies the vault now carries `pref_offline = Days90`
        // (not clobbered with `Off`).
        let dir_d = TempDir::new().unwrap();
        let secrets_d = Arc::new(MemorySecrets::default());
        let core_d =
            crate::MailxCore::open(dir_d.path(), secrets_d, Handle::current(), noop_events)
                .unwrap();
        core_d
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: legacy_backend(),
                categories: cats_on,
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_d
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("legacy-pass-1".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();
        assert_eq!(
            core_d
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .mail
                .offline_window,
            crate::settings::OfflineWindow::Days90
        );

        legacy_server.abort();
        server_task.abort();
    }

    #[test]
    fn legacy_categories_json_backcompat_and_defaults() {
        let legacy_off: model::E2eeSyncCategories =
            serde_json::from_str(r#"{"organize":false}"#).unwrap();
        assert!(legacy_off.accounts);
        assert!(
            !legacy_off.contacts,
            "missing contacts must inherit organize=false"
        );
        assert!(!legacy_off.organize);
        assert!(legacy_off.compose_assets);
        assert!(legacy_off.preferences);
        assert!(legacy_off.openpgp, "missing openpgp defaults to true");
        assert!(!legacy_off.secrets);
        assert!(!legacy_off.network_routes);
        assert!(!legacy_off.offline_cache);

        let empty: model::E2eeSyncCategories = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, model::E2eeSyncCategories::default());
        assert!(empty.accounts);
        assert!(empty.contacts);
        assert!(empty.compose_assets);
        assert!(empty.organize);
        assert!(empty.preferences);
        assert!(empty.openpgp);
        assert!(!empty.secrets);
        assert!(!empty.network_routes);
        assert!(!empty.offline_cache);

        let explicit: model::E2eeSyncCategories =
            serde_json::from_str(r#"{"organize":false,"contacts":true,"openpgp":false}"#).unwrap();
        assert!(!explicit.organize);
        assert!(explicit.contacts);
        assert!(!explicit.openpgp);
    }

    fn seed_remote_folders(
        core: &crate::MailxCore,
        account_id: &str,
        names: &[(&str, crate::mail::FolderRole)],
    ) {
        use crate::sync::folders::FolderRecord;
        let mut accounts = core.accounts().unwrap();
        let source_id: String = accounts
            .storage()
            .db
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [account_id],
                |r| r.get(0),
            )
            .unwrap();
        let records: Vec<FolderRecord> = names
            .iter()
            .map(|(name, role)| FolderRecord {
                remote_name: (*name).to_owned(),
                parent_remote_name: None,
                name: (*name).to_owned(),
                delimiter: Some("/".to_owned()),
                role: *role,
                selectable: true,
                attributes: Vec::new(),
                status: None,
            })
            .collect();
        assert!(
            accounts
                .storage_mut()
                .replace_folders(account_id, &source_id, &records, "2026-01-01T00:00:00Z")
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn account_order_folder_prefs_role_overrides_sent_folder_and_keep_offline_isolation() {
        use crate::mail::{FolderPreferencePatch, FolderRole};
        use crate::settings::LayoutSettingsPatch;

        let (addr, server_task) = spawn_mock_webdav().await;
        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let webdav_backend = || {
            Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            })
        };

        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();
        let acct_a1 = core_a
            .accounts()
            .unwrap()
            .create(make_imap_account_request(
                "one@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let acct_a2 = core_a
            .accounts()
            .unwrap()
            .create(make_imap_account_request(
                "two@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();

        seed_remote_folders(
            &core_a,
            &acct_a1.id,
            &[
                ("INBOX", FolderRole::Inbox),
                ("CustomSent", FolderRole::Other),
                ("Projects", FolderRole::Other),
            ],
        );
        let folders_a1 = core_a.mail_folders(&acct_a1.id).unwrap();
        let custom_sent_a = folders_a1.iter().find(|f| f.name == "CustomSent").unwrap();
        let projects_a = folders_a1.iter().find(|f| f.name == "Projects").unwrap();

        // Device A sets account_order [acct_a2, acct_a1], custom sent_folder on primary identity,
        // folder role override (Archive -> Projects), and folder preferences including keep_offline=true.
        let order_patch = SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                account_order: Some(vec![acct_a2.id.clone(), acct_a1.id.clone()]),
                ..Default::default()
            }),
            ..Default::default()
        };
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(order_patch.clone())
            .unwrap();
        core_a.notify_settings_patch_dirty(&order_patch);
        core_a
            .identity_save_primary(crate::SavePrimaryIdentityRequest {
                account_id: acct_a1.id.clone(),
                sent_folder: Some(Some(custom_sent_a.id.clone())),
                reply_to: None,
                bcc: None,
            })
            .unwrap();
        core_a
            .set_folder_role_override(&acct_a1.id, FolderRole::Archive, Some(&projects_a.id))
            .unwrap();
        core_a
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: projects_a.id.clone(),
                pinned: Some(true),
                pinned_alias: Some("Work Projects".into()),
                hidden: Some(false),
                sync_paused: Some(true),
                keep_offline: Some(true),
            })
            .unwrap();
        core_a
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: custom_sent_a.id.clone(),
                pinned: None,
                pinned_alias: None,
                hidden: Some(true),
                sync_paused: None,
                keep_offline: None,
            })
            .unwrap();

        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("folder-sync-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        // Device B starts with a third local-only account and joins BEFORE remote folders arrive.
        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop_events,
        )
        .unwrap();
        let local_extra = core_b
            .accounts()
            .unwrap()
            .create(make_imap_account_request(
                "local-only@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let b_local_order_patch = SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                account_order: Some(vec![local_extra.id.clone()]),
                ..Default::default()
            }),
            ..Default::default()
        };
        core_b
            .e2ee_sync()
            .settings_store()
            .patch(b_local_order_patch.clone())
            .unwrap();
        core_b.notify_settings_patch_dirty(&b_local_order_patch);
        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("folder-sync-pass".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();

        // Account order converged and preserved Device B's extra local account at the tail.
        let b_order = core_b
            .e2ee_sync()
            .settings_store()
            .get()
            .unwrap()
            .settings
            .layout
            .account_order
            .clone();
        assert_eq!(
            b_order,
            vec![
                acct_a2.id.clone(),
                acct_a1.id.clone(),
                local_extra.id.clone()
            ]
        );

        // Folder-dependent records must be parked in e2ee_sync_pending (not lost/tombstoned).
        let pending_before = core_b
            .accounts()
            .unwrap()
            .storage()
            .list_e2ee_pending()
            .unwrap();
        assert!(
            pending_before.len() >= 3,
            "expected folder_pref/role/sent_folder records parked in pending, got {}",
            pending_before.len()
        );

        // Now remote folders arrive on Device B, and Device B sets local keep_offline=false on Projects.
        seed_remote_folders(
            &core_b,
            &acct_a1.id,
            &[
                ("INBOX", FolderRole::Inbox),
                ("CustomSent", FolderRole::Other),
                ("Projects", FolderRole::Other),
            ],
        );
        let folders_b1 = core_b.mail_folders(&acct_a1.id).unwrap();
        let projects_b_id = folders_b1
            .iter()
            .find(|f| f.name == "Projects")
            .unwrap()
            .id
            .clone();
        let custom_sent_b_id = folders_b1
            .iter()
            .find(|f| f.name == "CustomSent")
            .unwrap()
            .id
            .clone();
        core_b
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: projects_b_id.clone(),
                pinned: None,
                pinned_alias: None,
                hidden: None,
                sync_paused: None,
                keep_offline: Some(false),
            })
            .unwrap();

        // Trigger local pending replay via unlocked sync manager (zero network required).
        assert!(core_b.e2ee_sync().replay_pending_if_unlocked() >= 3);
        assert!(
            core_b
                .accounts()
                .unwrap()
                .storage()
                .list_e2ee_pending()
                .unwrap()
                .is_empty()
        );

        let b_folders_after = core_b.mail_folders(&acct_a1.id).unwrap();
        let b_projects = b_folders_after
            .iter()
            .find(|f| f.id == projects_b_id)
            .unwrap();
        assert!(b_projects.pinned_position.is_some());
        assert_eq!(b_projects.pinned_alias.as_deref(), Some("Work Projects"));
        assert!(b_projects.sync_paused);
        assert!(
            !b_projects.keep_offline,
            "keep_offline must stay strictly device-local"
        );
        let b_custom_sent = b_folders_after
            .iter()
            .find(|f| f.id == custom_sent_b_id)
            .unwrap();
        assert!(b_custom_sent.hidden);

        let b_roles = core_b.folder_role_overrides(&acct_a1.id).unwrap();
        let b_archive = b_roles
            .roles
            .iter()
            .find(|r| r.role == FolderRole::Archive)
            .unwrap();
        assert_eq!(
            b_archive.override_folder_id.as_deref(),
            Some(projects_b_id.as_str())
        );

        let b_primary = core_b
            .identities_list()
            .unwrap()
            .into_iter()
            .find(|i| i.account_id == acct_a1.id && i.is_primary)
            .unwrap();
        assert_eq!(
            b_primary.sent_folder.as_deref(),
            Some(custom_sent_b_id.as_str())
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn contacts_category_isolation_aggregations_and_suppressions_roundtrip() {
        use crate::contacts::{ContactEmailInput, UpsertContactGroupInput, UpsertContactInput};
        use crate::events::MailChangeSource;
        use crate::mail::CreateMailTagRequest;

        let (addr, server_task) = spawn_mock_webdav().await;
        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let webdav_backend = || {
            Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            })
        };

        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();

        let contact = core_a
            .upsert_contact(UpsertContactInput {
                id: None,
                display_name: "Bob Builder".into(),
                emails: vec![ContactEmailInput {
                    address: "bob@example.test".into(),
                    label: "work".into(),
                    is_primary: true,
                }],
                company: "Acme".into(),
                title: "Eng".into(),
                phone: String::new(),
                notes: "VIP".into(),
                is_starred: false,
                group_ids: Vec::new(),
            })
            .unwrap();
        core_a
            .upsert_contact_group(UpsertContactGroupInput {
                id: None,
                name: "Team".into(),
                member_contact_ids: Some(vec![contact.id.clone()]),
            })
            .unwrap();
        core_a
            .set_contact_aggregation_with_options(
                "alerts@service.test",
                Some("Alerts Bot"),
                true,
                Some("Service Alerts"),
                Some(true),
                false,
            )
            .unwrap();
        core_a
            .set_suggestion_suppression("noreply@noisy.test", true)
            .unwrap();
        core_a
            .create_mail_tag(
                &CreateMailTagRequest {
                    name: "Urgent".into(),
                    color: "#ef4444".into(),
                },
                MailChangeSource::User,
            )
            .unwrap();

        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("contacts-sync-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        // Device B joins with contacts=false, organize=true -> gets tag, skips contacts/aggregations/suppressions,
        // and does NOT wipe them from the remote vault.
        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop_events,
        )
        .unwrap();
        let cats_no_contacts = model::E2eeSyncCategories {
            contacts: false,
            ..model::E2eeSyncCategories::default()
        };
        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: cats_no_contacts,
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("contacts-sync-pass".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();

        assert_eq!(core_b.list_mail_tags().unwrap().len(), 1);
        assert!(
            core_b
                .accounts()
                .unwrap()
                .storage()
                .export_synced_contacts()
                .unwrap()
                .is_empty()
        );
        assert!(
            core_b
                .accounts()
                .unwrap()
                .storage()
                .export_synced_contact_aggregations()
                .unwrap()
                .is_empty()
        );
        assert!(
            core_b
                .accounts()
                .unwrap()
                .storage()
                .export_synced_contact_suppressions()
                .unwrap()
                .is_empty()
        );

        // Now enable contacts=true on Device B and sync -> contacts, group, aggregation, suppression all arrive.
        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();

        let b_contacts = core_b
            .accounts()
            .unwrap()
            .storage()
            .export_synced_contacts()
            .unwrap();
        assert_eq!(b_contacts.len(), 1);
        assert_eq!(b_contacts[0].display_name, "Bob Builder");
        let b_groups = core_b
            .accounts()
            .unwrap()
            .storage()
            .export_synced_contact_groups()
            .unwrap();
        assert_eq!(b_groups.len(), 1);
        assert_eq!(b_groups[0].name, "Team");
        let b_aggs = core_b
            .accounts()
            .unwrap()
            .storage()
            .export_synced_contact_aggregations()
            .unwrap();
        assert_eq!(b_aggs.len(), 1);
        assert_eq!(b_aggs[0].address, "alerts@service.test");
        assert_eq!(b_aggs[0].custom_name.as_deref(), Some("Service Alerts"));
        assert!(b_aggs[0].group_by_subject);
        let b_supps = core_b
            .accounts()
            .unwrap()
            .storage()
            .export_synced_contact_suppressions()
            .unwrap();
        assert_eq!(b_supps, vec!["noreply@noisy.test".to_owned()]);

        // Remove aggregation and suppression on Device A -> tombstone propagates to Device B.
        core_a
            .set_contact_aggregation_with_options(
                "alerts@service.test",
                Some("Alerts Bot"),
                false,
                None,
                None,
                false,
            )
            .unwrap();
        core_a
            .set_suggestion_suppression("noreply@noisy.test", false)
            .unwrap();
        core_a.e2ee_sync().run_now().await.unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();

        assert!(
            core_b
                .accounts()
                .unwrap()
                .storage()
                .export_synced_contact_aggregations()
                .unwrap()
                .is_empty()
        );
        assert!(
            core_b
                .accounts()
                .unwrap()
                .storage()
                .export_synced_contact_suppressions()
                .unwrap()
                .is_empty()
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn sidebar_alert_rules_now_ambient_and_local_only_general_boundary() {
        use crate::events::MailChangeSource;
        use crate::mail::{CreateMailTagRequest, FolderRole};
        use crate::settings::{
            BadgeSettings, CloseBehavior, GeneralSettings, LayoutSettingsPatch, NotificationScope,
            NotificationSettings, NowAmbientMode, NowSettings, SidebarSettings, UpdateSource,
        };

        let (addr, server_task) = spawn_mock_webdav().await;
        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let webdav_backend = || {
            Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            })
        };

        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();
        let acct_a = core_a
            .accounts()
            .unwrap()
            .create(make_imap_account_request(
                "prefs@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        seed_remote_folders(
            &core_a,
            &acct_a.id,
            &[
                ("INBOX", FolderRole::Inbox),
                ("Receipts", FolderRole::Other),
            ],
        );
        let receipts_a = core_a
            .mail_folders(&acct_a.id)
            .unwrap()
            .into_iter()
            .find(|f| f.name == "Receipts")
            .unwrap();
        let tag_a = core_a
            .create_mail_tag(
                &CreateMailTagRequest {
                    name: "Finance".into(),
                    color: "#10b981".into(),
                },
                MailChangeSource::User,
            )
            .unwrap();

        let patch_a = SettingsPatch {
            general: Some(GeneralSettings {
                auto_update: false,
                update_source: UpdateSource::Cnb,
                close_behavior: CloseBehavior::Quit,
                ..GeneralSettings::default()
            }),
            layout: Some(LayoutSettingsPatch {
                nav_width: Some(300),
                sidebar: Some(SidebarSettings {
                    header: vec!["now".into()],
                    main: vec!["inbox".into(), "starred".into()],
                    more: vec!["archive".into()],
                    hidden: vec!["junk".into()],
                    sections: vec!["pinned".into(), "accounts".into()],
                    collapsed_sections: vec!["accounts".into()],
                    hide_tags_section: true,
                    pinned_tag_ids: vec![tag_a.id.clone()],
                    pinned_order: vec![
                        format!("tag:{}", tag_a.id),
                        format!("folder:{}", receipts_a.id),
                    ],
                    archived_placement: std::collections::BTreeMap::from([(
                        acct_a.id.clone(),
                        receipts_a.id.clone(),
                    )]),
                }),
                ..Default::default()
            }),
            notifications: Some(NotificationSettings {
                enabled: false,
                tray_flash: true,
                muted_accounts: vec![acct_a.id.clone()],
                muted_senders: vec!["promo@shop.test".into()],
                scope: NotificationScope::PriorityOnly,
                ..NotificationSettings::default()
            }),
            badge: Some(BadgeSettings {
                enabled: false,
                excluded_accounts: vec![acct_a.id.clone()],
                include_reminders: false,
            }),
            now: Some(NowSettings {
                arrangement: crate::settings::NowArrangement::Auto,
                order: Vec::new(),
                hidden: vec!["cleanup".into()],
                ambient_mode: NowAmbientMode::Static,
                ambient_scene: "winter".into(),
            }),
            ..Default::default()
        };
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(patch_a.clone())
            .unwrap();
        core_a.notify_settings_patch_dirty(&patch_a);

        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("prefs-sync-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        // Device B configures distinct device-local settings before joining.
        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop_events,
        )
        .unwrap();
        let patch_b = SettingsPatch {
            general: Some(GeneralSettings {
                auto_update: true,
                update_source: UpdateSource::Github,
                close_behavior: CloseBehavior::Background,
                ..GeneralSettings::default()
            }),
            layout: Some(LayoutSettingsPatch {
                nav_width: Some(240),
                sidebar: Some(SidebarSettings {
                    collapsed_sections: vec!["tags".into()],
                    ..SidebarSettings::default()
                }),
                ..Default::default()
            }),
            notifications: Some(NotificationSettings {
                enabled: true,
                tray_flash: false,
                ..NotificationSettings::default()
            }),
            badge: Some(BadgeSettings {
                enabled: true,
                ..BadgeSettings::default()
            }),
            ..Default::default()
        };
        core_b
            .e2ee_sync()
            .settings_store()
            .patch(patch_b.clone())
            .unwrap();
        core_b.notify_settings_patch_dirty(&patch_b);

        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("prefs-sync-pass".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();

        // Remote folders arrive on Device B -> replay resolves sidebar folder:<local_id>.
        seed_remote_folders(
            &core_b,
            &acct_a.id,
            &[
                ("INBOX", FolderRole::Inbox),
                ("Receipts", FolderRole::Other),
            ],
        );
        let receipts_b = core_b
            .mail_folders(&acct_a.id)
            .unwrap()
            .into_iter()
            .find(|f| f.name == "Receipts")
            .unwrap();
        assert!(core_b.e2ee_sync().replay_pending_if_unlocked() >= 1);

        let b_settings = core_b.e2ee_sync().settings_store().get().unwrap().settings;
        // Synced portable settings converged:
        assert_eq!(b_settings.layout.sidebar.header, vec!["now"]);
        assert_eq!(b_settings.layout.sidebar.main, vec!["inbox", "starred"]);
        assert_eq!(b_settings.layout.sidebar.more, vec!["archive"]);
        assert_eq!(b_settings.layout.sidebar.hidden, vec!["junk"]);
        assert!(b_settings.layout.sidebar.hide_tags_section);
        assert_eq!(
            b_settings.layout.sidebar.pinned_tag_ids,
            vec![tag_a.id.clone()]
        );
        assert_eq!(
            b_settings.layout.sidebar.pinned_order,
            vec![
                format!("tag:{}", tag_a.id),
                format!("folder:{}", receipts_b.id)
            ]
        );
        assert_eq!(
            b_settings.layout.sidebar.archived_placement,
            std::collections::BTreeMap::from([(acct_a.id.clone(), receipts_b.id.clone())])
        );

        // Switching archived_placement to "__start__" and then resetting to empty both sync across devices.
        let start_patch = SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                sidebar: Some(SidebarSettings {
                    archived_placement: std::collections::BTreeMap::from([(
                        acct_a.id.clone(),
                        "__start__".to_owned(),
                    )]),
                    ..core_a
                        .e2ee_sync()
                        .settings_store()
                        .get()
                        .unwrap()
                        .settings
                        .layout
                        .sidebar
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(start_patch.clone())
            .unwrap();
        core_a.notify_settings_patch_dirty(&start_patch);
        core_a.e2ee_sync().run_now().await.unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();
        assert_eq!(
            core_b
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .layout
                .sidebar
                .archived_placement,
            std::collections::BTreeMap::from([(acct_a.id.clone(), "__start__".to_owned())])
        );

        let reset_patch = SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                sidebar: Some(SidebarSettings {
                    archived_placement: std::collections::BTreeMap::new(),
                    ..core_a
                        .e2ee_sync()
                        .settings_store()
                        .get()
                        .unwrap()
                        .settings
                        .layout
                        .sidebar
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(reset_patch.clone())
            .unwrap();
        core_a.notify_settings_patch_dirty(&reset_patch);
        core_a.e2ee_sync().run_now().await.unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();
        assert!(
            core_b
                .e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .layout
                .sidebar
                .archived_placement
                .is_empty()
        );
        assert_eq!(
            b_settings.notifications.muted_accounts,
            vec![acct_a.id.clone()]
        );
        assert_eq!(
            b_settings.notifications.muted_senders,
            vec!["promo@shop.test".to_owned()]
        );
        assert_eq!(
            b_settings.notifications.scope,
            NotificationScope::PriorityOnly
        );
        assert_eq!(b_settings.badge.excluded_accounts, vec![acct_a.id.clone()]);
        assert!(!b_settings.badge.include_reminders);
        assert_eq!(b_settings.now.ambient_mode, NowAmbientMode::Static);
        assert_eq!(b_settings.now.ambient_scene, "winter");
        assert_eq!(b_settings.now.hidden, vec!["cleanup".to_owned()]);

        // Device-local fields on Device B stayed strictly untouched:
        assert_eq!(b_settings.layout.nav_width, 240);
        assert_eq!(
            b_settings.layout.sidebar.collapsed_sections,
            vec!["tags".to_owned()]
        );
        assert!(b_settings.notifications.enabled);
        assert!(!b_settings.notifications.tray_flash);
        assert!(b_settings.badge.enabled);
        assert!(b_settings.general.auto_update);
        assert_eq!(b_settings.general.update_source, UpdateSource::Github);
        assert_eq!(b_settings.general.close_behavior, CloseBehavior::Background);

        server_task.abort();
    }

    #[tokio::test]
    async fn openpgp_public_secret_sender_key_boundary_and_clear_remote_secrets_preserves_local_keys()
     {
        use crate::openpgp::{GenerateOpenPgpKeyRequest, OpenPgpKeyAlgorithm};

        let (addr, server_task) = spawn_mock_webdav().await;
        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let webdav_backend = || {
            Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            })
        };

        let dir_a = TempDir::new().unwrap();
        let secrets_a = Arc::new(MemorySecrets::default());
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            secrets_a.clone(),
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();
        core_a
            .accounts()
            .unwrap()
            .create(make_imap_account_request(
                "alice@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let generated = core_a
            .openpgp_generate_key(GenerateOpenPgpKeyRequest {
                address: "alice@example.test".into(),
                name: "Alice".into(),
                algorithm: OpenPgpKeyAlgorithm::Curve25519,
                expires_in_days: Some(365),
            })
            .unwrap();
        let fp = generated.fingerprint.clone();

        // Phase 1: openpgp=true, secrets=false -> public key & sender binding uploaded, NO private key uploaded.
        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("pgp-sync-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        let dir_b = TempDir::new().unwrap();
        let secrets_b = Arc::new(MemorySecrets::default());
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            secrets_b.clone(),
            Handle::current(),
            noop_events,
        )
        .unwrap();
        // Seed one local account so first-join triggers the merge preview confirmation step.
        core_b
            .accounts()
            .unwrap()
            .create(make_imap_account_request(
                "local-b@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        let preview_outcome = core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("pgp-sync-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        match preview_outcome {
            E2eeSetupOrUnlockOutcome::NeedsMergeConfirmation { preview } => {
                assert_eq!(preview.remote_openpgp_key_count, 1);
                assert!(!preview.has_remote_secrets);
            }
            other => panic!("expected merge preview, got {other:?}"),
        }
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("pgp-sync-pass".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();

        let b_state_phase1 = core_b.openpgp_state().unwrap();
        assert_eq!(b_state_phase1.keys.len(), 1);
        assert_eq!(b_state_phase1.keys[0].fingerprint, fp);
        assert!(
            !b_state_phase1.keys[0].has_secret,
            "private key must NOT sync when secrets=false"
        );
        assert!(
            b_state_phase1.sender_keys.is_empty(),
            "sender key binding waits in e2ee_sync_pending until secret key exists locally"
        );
        assert!(
            !core_b
                .accounts()
                .unwrap()
                .storage()
                .list_e2ee_pending()
                .unwrap()
                .is_empty()
        );

        // Phase 2: enable secrets=true on both devices -> secret key syncs re-protected with fresh local secret_ref
        // and sender binding resolves automatically.
        let cats_with_secrets = model::E2eeSyncCategories {
            secrets: true,
            ..model::E2eeSyncCategories::default()
        };
        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: cats_with_secrets.clone(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a.e2ee_sync().run_now().await.unwrap();

        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: cats_with_secrets,
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();

        let b_state_phase2 = core_b.openpgp_state().unwrap();
        assert_eq!(b_state_phase2.keys.len(), 1);
        assert!(b_state_phase2.keys[0].has_secret);
        assert_eq!(b_state_phase2.sender_keys.len(), 1);
        assert_eq!(b_state_phase2.sender_keys[0].address, "alice@example.test");
        assert_eq!(b_state_phase2.sender_keys[0].fingerprint, fp);

        // Verify Device B's secret key is locally unlockable with its own fresh SecretStore entry.
        let (_, _, ref_a) = core_a.accounts().unwrap().openpgp_own_key(&fp).unwrap();
        let (_, sec_b, ref_b) = core_b.accounts().unwrap().openpgp_own_key(&fp).unwrap();
        assert_ne!(ref_a, ref_b, "Device B must allocate its own secret_ref");
        let pass_a = secrets_a.get(&ref_a).unwrap().unwrap();
        let pass_b = secrets_b.get(&ref_b).unwrap().unwrap();
        assert_ne!(
            pass_a.expose_secret(),
            pass_b.expose_secret(),
            "Device B must re-protect with a fresh device-local passphrase"
        );
        crate::openpgp::unlock_secret_bytes(&sec_b, &pass_b)
            .expect("Device B must unlock its re-protected secret key");

        // Phase 3: clear_remote_secrets removes cloud secret_openpgp without deleting local private keys on either device,
        // and subsequent sync rounds on Device B MUST NOT resurrect the cleared secret_openpgp back into the vault.
        core_a.e2ee_sync().clear_remote_secrets().await.unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();
        core_a.e2ee_sync().run_now().await.unwrap();

        let a_after_clear = core_a.openpgp_state().unwrap();
        assert!(a_after_clear.keys[0].has_secret);
        assert_eq!(a_after_clear.sender_keys.len(), 1);
        let b_after_clear = core_b.openpgp_state().unwrap();
        assert!(
            b_after_clear.keys[0].has_secret,
            "secret_openpgp tombstone must NEVER delete an existing local private key"
        );
        assert_eq!(b_after_clear.sender_keys.len(), 1);

        // Fresh Device C joining with openpgp=false, secrets=true verifies both that
        // cloud secrets stay cleared (zero resurrection) and openpgp=false skips OpenPGP keys.
        let dir_c = TempDir::new().unwrap();
        let core_c = crate::MailxCore::open(
            dir_c.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        )
        .unwrap();
        core_c
            .accounts()
            .unwrap()
            .create(make_imap_account_request(
                "local-c@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        core_c
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories {
                    openpgp: false,
                    secrets: true,
                    ..model::E2eeSyncCategories::default()
                },
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        match core_c
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("pgp-sync-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap()
        {
            E2eeSetupOrUnlockOutcome::NeedsMergeConfirmation { preview } => {
                assert!(
                    !preview.has_remote_secrets,
                    "cleared secret_openpgp must not be resurrected by subsequent syncs"
                );
            }
            other => panic!("expected merge preview, got {other:?}"),
        }
        core_c
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("pgp-sync-pass".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();
        assert!(
            core_c.openpgp_state().unwrap().keys.is_empty(),
            "openpgp=false must not import OpenPGP keys even when secrets=true"
        );

        // Phase 4: Re-enabling secrets=true on Device A after clear_remote_secrets MUST re-upload
        // secret_openpgp cleanly (not remain permanently stranded as a tombstone).
        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories {
                    secrets: true,
                    ..model::E2eeSyncCategories::default()
                },
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a.e2ee_sync().run_now().await.unwrap();

        // Phase 5: A public-only peer (Device D, openpgp=true, secrets=false) deleting the public key
        // MUST NOT destroy Device A's or Device B's irreplaceable local OpenPGP private keys!
        let dir_d = TempDir::new().unwrap();
        let core_d = crate::MailxCore::open(
            dir_d.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        )
        .unwrap();
        core_d
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_d
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("pgp-sync-pass".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();
        let d_state = core_d.openpgp_state().unwrap();
        assert_eq!(d_state.keys.len(), 1);
        assert!(!d_state.keys[0].has_secret);
        core_d
            .openpgp_delete_key(crate::openpgp::DeleteOpenPgpKeyRequest {
                fingerprint: fp.clone(),
                confirm_secret: false,
            })
            .unwrap();
        core_d.e2ee_sync().run_now().await.unwrap();

        // Device B syncs the remote OPENPGP_KEY tombstone -> MUST keep its local private key,
        // and a subsequent sync on Device B MUST NOT synthesize a SECRET_OPENPGP tombstone!
        core_b.e2ee_sync().run_now().await.unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();
        let b_after_peer_delete = core_b.openpgp_state().unwrap();
        assert_eq!(b_after_peer_delete.keys.len(), 1);
        assert!(
            b_after_peer_delete.keys[0].has_secret,
            "remote OPENPGP_KEY tombstone must NEVER destroy a local private key"
        );
        // Fresh Device E joining with openpgp=true, secrets=true still retrieves the secret key
        // because Device D (public-only peer) did not tombstone SECRET_OPENPGP and Device B did not synthesize one.
        let dir_e = TempDir::new().unwrap();
        let core_e = crate::MailxCore::open(
            dir_e.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        )
        .unwrap();
        core_e
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories {
                    secrets: true,
                    ..model::E2eeSyncCategories::default()
                },
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_e
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("pgp-sync-pass".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::Merge),
            })
            .await
            .unwrap();
        let e_state = core_e.openpgp_state().unwrap();
        assert_eq!(e_state.keys.len(), 1);
        assert!(
            e_state.keys[0].has_secret,
            "public-only peer delete must not cause owner device to wipe remote SECRET_OPENPGP"
        );
        // Running restore_from_remote on Device B also MUST preserve its local private key!
        core_b.e2ee_sync().restore_from_remote().await.unwrap();
        let b_after_restore = core_b.openpgp_state().unwrap();
        assert_eq!(b_after_restore.keys.len(), 1);
        assert!(
            b_after_restore.keys[0].has_secret,
            "restore_from_remote must NEVER destroy a local private key"
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn passphrase_repack_and_clear_secrets_survive_false_412_and_guard_concurrent_slot_and_foreign_records()
     {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        #[derive(Default)]
        struct DavState {
            ver: u64,
            bytes: Option<Vec<u8>>,
            // When true, rejects every PUT carrying `If-Match:` with 412 while keeping the same ETag.
            false_412_on_if_match: bool,
            // One-shot hook: on the next conditional PUT, mutate the stored doc's passphrase slot
            // and return 412 to simulate concurrent passphrase rotation on another device.
            swap_passphrase_slot_once: bool,
        }

        let dav = Arc::new(Mutex::new(DavState::default()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let dav_bg = dav.clone();
        let server_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let dav = dav_bg.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let head = String::from_utf8_lossy(&buf[..pos]);
                            for line in head.lines().skip(1) {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = header_end else { return };
                    let head_str = String::from_utf8_lossy(&buf[..end]);
                    let first = head_str.lines().next().unwrap_or("");
                    let method = first.split_whitespace().next().unwrap_or("GET");
                    let has_if_match = head_str
                        .lines()
                        .skip(1)
                        .any(|l| l.to_ascii_lowercase().starts_with("if-match:"));
                    let body = &buf[end..buf.len().min(end + content_len)];

                    let (resp_head, resp_body) = match method {
                        "PUT" => {
                            let mut st = dav.lock().unwrap();
                            if st.swap_passphrase_slot_once && has_if_match {
                                st.swap_passphrase_slot_once = false;
                                if let Some(ref raw) = st.bytes {
                                    let mut doc: SyncDocument =
                                        serde_json::from_slice(raw).unwrap();
                                    if let Some(slot) =
                                        doc.key_slots.iter_mut().find(|s| s.kind == "passphrase")
                                    {
                                        slot.kdf.salt_b64 = "Y29uY3VycmVudHNhbHQxMjM=".to_owned();
                                    }
                                    st.bytes = Some(serde_json::to_vec(&doc).unwrap());
                                    st.ver += 1;
                                }
                                (
                                    "HTTP/1.1 412 Precondition Failed\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                        .to_owned(),
                                    Vec::new(),
                                )
                            } else if st.false_412_on_if_match && has_if_match {
                                (
                                    "HTTP/1.1 412 Precondition Failed\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                        .to_owned(),
                                    Vec::new(),
                                )
                            } else {
                                st.ver += 1;
                                st.bytes = Some(body.to_vec());
                                (
                                    format!(
                                        "HTTP/1.1 201 Created\r\nETag: \"v{}\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                        st.ver
                                    ),
                                    Vec::new(),
                                )
                            }
                        }
                        "GET" => {
                            let st = dav.lock().unwrap();
                            match &st.bytes {
                                Some(b) => (
                                    format!(
                                        "HTTP/1.1 200 OK\r\nETag: \"v{}\"\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                                        st.ver,
                                        b.len()
                                    ),
                                    b.clone(),
                                ),
                                None => (
                                    "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                        .to_owned(),
                                    Vec::new(),
                                ),
                            }
                        }
                        _ => (
                            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                .to_owned(),
                            Vec::new(),
                        ),
                    };
                    let _ = sock.write_all(resp_head.as_bytes()).await;
                    if !resp_body.is_empty() {
                        let _ = sock.write_all(&resp_body).await;
                    }
                });
            }
        });

        let make_cfg = |secrets_on: bool| E2eeSyncConfigInput {
            backend: Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            }),
            categories: model::E2eeSyncCategories {
                secrets: secrets_on,
                ..model::E2eeSyncCategories::default()
            },
            auto_sync: false,
            route: ServiceRoute::Direct,
            route_password: SecretUpdate::Keep,
        };

        let noop: Events = Arc::new(|_: &CoreEvent| {});
        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop.clone(),
        )
        .unwrap();
        core_a
            .create_account(make_imap_account_request(
                "cas@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        core_a.e2ee_sync().save_config(make_cfg(true)).unwrap();
        let init = core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("pass-1".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        let recovery_phrase = match init {
            E2eeSetupOrUnlockOutcome::Ready {
                recovery_key: Some(rk),
                ..
            } => rk.words.join(" "),
            other => panic!("expected Ready with recovery key, got {other:?}"),
        };

        // Enable false-412 proxy mode: change_passphrase, reset_passphrase, and clear_remote_secrets
        // MUST all recover via CAS re-fetch + unconditional escape instead of failing with SyncRemoteConflict.
        dav.lock().unwrap().false_412_on_if_match = true;

        core_a
            .e2ee_sync()
            .change_passphrase(E2eeChangePassphraseRequest {
                current_passphrase: Some(SecretValue::new("pass-1".into())),
                new_passphrase: SecretValue::new("pass-2".into()),
            })
            .await
            .unwrap();

        core_a
            .e2ee_sync()
            .reset_passphrase(E2eeResetPassphraseRequest {
                recovery_key: SecretValue::new(recovery_phrase),
                new_passphrase: SecretValue::new("pass-3".into()),
            })
            .await
            .unwrap();

        let cleared = core_a.e2ee_sync().clear_remote_secrets().await.unwrap();
        assert!(!cleared.categories.secrets);

        // H1 check: Device B joins with pass-3 and pushes a new tag while Device A is behind.
        // When Device A runs `change_passphrase` on that newer remote doc, A's `last_remote_etag`
        // MUST be cleared to `None` so Device A's next probe/sync pulls Device B's tag.
        dav.lock().unwrap().false_412_on_if_match = false;
        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop,
        )
        .unwrap();
        core_b.e2ee_sync().save_config(make_cfg(false)).unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("pass-3".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        core_b
            .create_mail_tag(
                &crate::mail::CreateMailTagRequest {
                    name: "FromB".into(),
                    color: "#ef4444".into(),
                },
                crate::events::MailChangeSource::User,
            )
            .unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();

        core_a
            .e2ee_sync()
            .change_passphrase(E2eeChangePassphraseRequest {
                current_passphrase: Some(SecretValue::new("pass-3".into())),
                new_passphrase: SecretValue::new("pass-4".into()),
            })
            .await
            .unwrap();
        {
            let svc_arc = core_a.e2ee_sync().service.upgrade().unwrap();
            let svc = lock_service(&svc_arc);
            let row = svc.storage().ensure_e2ee_sync_state().unwrap();
            assert!(
                row.last_remote_etag.is_none(),
                "repacking a foreign remote revision must clear last_remote_etag so unapplied records are pulled"
            );
        }
        // Lightweight probe sync (force_pull=false) MUST pull Device B's tag now!
        core_a
            .e2ee_sync()
            .run_sync_internal(
                false,
                E2eeMergeStrategy::Merge,
                false,
                E2eeSyncOperation::Probe,
            )
            .await
            .unwrap();
        assert!(
            core_a
                .list_mail_tags()
                .unwrap()
                .iter()
                .any(|t| t.name == "FromB"),
            "Device A must pull unapplied foreign tag after passphrase repack"
        );

        // H2 check: concurrent passphrase slot rotation on retry MUST fail with SyncRemoteConflict.
        dav.lock().unwrap().swap_passphrase_slot_once = true;
        let err = core_a
            .e2ee_sync()
            .change_passphrase(E2eeChangePassphraseRequest {
                current_passphrase: Some(SecretValue::new("pass-4".into())),
                new_passphrase: SecretValue::new("pass-5".into()),
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::SyncRemoteConflict);

        server_task.abort();
    }

    #[tokio::test]
    async fn beta1_appearance_boolean_wire_compat_preserves_local_fields_and_converges_without_hlc_churn()
     {
        use crate::settings::{
            AppearanceSettings, ListDensity, NowAmbientMode, NowSettings, QuoteFoldMode, ThemeMode,
        };
        use serde::{Deserialize, Serialize};

        // Exact wire schema of released `mobile-v0.1.0-beta.1` (`fold_quoted_replies: bool`).
        #[derive(Debug, Deserialize, Serialize)]
        #[serde(rename_all = "camelCase", default)]
        struct Beta1AppearanceSettings {
            theme: ThemeMode,
            list_density: ListDensity,
            interface_font_size: u32,
            fold_quoted_replies: bool,
        }
        impl Default for Beta1AppearanceSettings {
            fn default() -> Self {
                Self {
                    theme: ThemeMode::System,
                    list_density: ListDensity::Comfortable,
                    interface_font_size: 16,
                    fold_quoted_replies: true,
                }
            }
        }

        let (addr, server_task) = spawn_mock_webdav().await;
        let noop: Events = Arc::new(|_: &CoreEvent| {});
        let make_cfg = || E2eeSyncConfigInput {
            backend: Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            }),
            categories: model::E2eeSyncCategories::default(),
            auto_sync: false,
            route: ServiceRoute::Direct,
            route_password: SecretUpdate::Keep,
        };

        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop.clone(),
        )
        .unwrap();
        let init_patch = SettingsPatch {
            appearance: Some(AppearanceSettings {
                fold_quoted_replies: QuoteFoldMode::ConversationOnly,
                window_translucency: true,
                ..Default::default()
            }),
            now: Some(NowSettings {
                ambient_mode: NowAmbientMode::Static,
                ambient_scene: "aurora".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(init_patch.clone())
            .unwrap();
        core_a.notify_settings_patch_dirty(&init_patch);
        core_a.e2ee_sync().save_config(make_cfg()).unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("compat-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        // Fetch raw remote document and verify `pref_appearance:singleton` decrypts into BOTH
        // `Beta1AppearanceSettings` (boolean true) AND carries `quoteFoldMode: "conversationOnly"`.
        let transport = WebDavTransport::new(
            &format!("http://{addr}/dav/"),
            "mailx/mailx-sync.v1.json",
            "alice".into(),
            Some(SecretValue::new("dav-pass".into())),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        let raw = transport.fetch_document().await.unwrap().unwrap();
        let doc: SyncDocument = serde_json::from_slice(&raw.bytes).unwrap();
        let dek = unwrap_dek_with_passphrase(
            &doc.vault_id,
            doc.format_version,
            &doc.key_slots,
            "compat-pass",
        )
        .unwrap();
        let env = doc.records.get("pref_appearance:singleton").unwrap();
        let plain = crypto::decrypt_record(
            &dek,
            &doc.vault_id,
            "pref_appearance:singleton",
            &env.kind,
            &env.id,
            &env.hlc,
            env.deleted,
            env.schema_version,
            &env.nonce_b64,
            &env.ciphertext_b64,
        )
        .unwrap();
        let beta1_conv: Beta1AppearanceSettings = serde_json::from_slice(&plain).unwrap();
        assert!(
            beta1_conv.fold_quoted_replies,
            "ConversationOnly must serialize foldQuotedReplies as bool(true) so mobile-v0.1.0-beta.1 never fails"
        );
        let raw_json: serde_json::Value = serde_json::from_slice(&plain).unwrap();
        assert_eq!(raw_json["foldQuotedReplies"], serde_json::Value::Bool(true));
        assert_eq!(raw_json["quoteFoldMode"], "conversationOnly");

        // Verify Always -> bool(true) + quoteFoldMode:"always" and Never -> bool(false) (no quoteFoldMode)
        // both decode cleanly on mobile-v0.1.0-beta.1.
        for (mode, expected_bool, expected_quote_fold_mode) in [
            (QuoteFoldMode::Always, true, Some("always")),
            (QuoteFoldMode::Never, false, None),
        ] {
            let mode_patch = SettingsPatch {
                appearance: Some(AppearanceSettings {
                    fold_quoted_replies: mode,
                    window_translucency: true,
                    ..Default::default()
                }),
                ..Default::default()
            };
            core_a
                .e2ee_sync()
                .settings_store()
                .patch(mode_patch.clone())
                .unwrap();
            core_a.notify_settings_patch_dirty(&mode_patch);
            core_a.e2ee_sync().run_now().await.unwrap();

            let raw_mode = transport.fetch_document().await.unwrap().unwrap();
            let doc_mode: SyncDocument = serde_json::from_slice(&raw_mode.bytes).unwrap();
            let env_mode = doc_mode.records.get("pref_appearance:singleton").unwrap();
            let plain_mode = crypto::decrypt_record(
                &dek,
                &doc_mode.vault_id,
                "pref_appearance:singleton",
                &env_mode.kind,
                &env_mode.id,
                &env_mode.hlc,
                env_mode.deleted,
                env_mode.schema_version,
                &env_mode.nonce_b64,
                &env_mode.ciphertext_b64,
            )
            .unwrap();
            let beta1_decoded: Beta1AppearanceSettings =
                serde_json::from_slice(&plain_mode).unwrap();
            assert_eq!(beta1_decoded.fold_quoted_replies, expected_bool);
            let mode_json: serde_json::Value = serde_json::from_slice(&plain_mode).unwrap();
            assert_eq!(
                mode_json.get("quoteFoldMode").and_then(|v| v.as_str()),
                expected_quote_fold_mode
            );
        }

        // Restore local ConversationOnly before testing mobile-v0.1.0-beta.1 write preservation.
        let restore_conv = SettingsPatch {
            appearance: Some(AppearanceSettings {
                fold_quoted_replies: QuoteFoldMode::ConversationOnly,
                window_translucency: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(restore_conv.clone())
            .unwrap();
        core_a.notify_settings_patch_dirty(&restore_conv);
        core_a.e2ee_sync().run_now().await.unwrap();
        let raw = transport.fetch_document().await.unwrap().unwrap();
        let doc: SyncDocument = serde_json::from_slice(&raw.bytes).unwrap();
        let latest_hlc =
            HlcTimestamp::parse(&doc.records.get("pref_appearance:singleton").unwrap().hlc)
                .unwrap();

        // Now simulate `mobile-v0.1.0-beta.1` writing an update (theme=Dark, foldQuotedReplies=true,
        // omitting `windowTranslucency` and `quoteFoldMode`) and a pre-ambient `pref_now` omitting `ambientMode`.
        let mut mutated_doc = doc.clone();
        let next_hlc = HlcTimestamp::tick(&latest_hlc, now_utc_ms() + 1_000, "beta1").encode();
        let beta1_payload = serde_json::to_vec(&Beta1AppearanceSettings {
            theme: ThemeMode::Dark,
            list_density: ListDensity::Compact,
            interface_font_size: 15,
            fold_quoted_replies: true,
        })
        .unwrap();
        let (nonce_b64, ciphertext_b64) = crypto::encrypt_record(
            &dek,
            &doc.vault_id,
            "pref_appearance:singleton",
            record_kinds::PREF_APPEARANCE,
            "singleton",
            &next_hlc,
            false,
            collector::CURRENT_SCHEMA_VERSION,
            &beta1_payload,
        )
        .unwrap();
        mutated_doc.records.insert(
            "pref_appearance:singleton".to_owned(),
            model::SyncRecordEnvelope {
                kind: record_kinds::PREF_APPEARANCE.to_owned(),
                id: "singleton".to_owned(),
                schema_version: collector::CURRENT_SCHEMA_VERSION,
                hlc: next_hlc,
                deleted: false,
                deleted_at_ms: None,
                nonce_b64,
                ciphertext_b64,
            },
        );
        let now_hlc =
            HlcTimestamp::tick(&HlcTimestamp::zero(), now_utc_ms() + 1_001, "beta1").encode();
        let legacy_now_payload = br#"{"arrangement":"fixed","order":[],"hidden":[]}"#;
        let (n_nonce, n_ct) = crypto::encrypt_record(
            &dek,
            &doc.vault_id,
            "pref_now:singleton",
            record_kinds::PREF_NOW,
            "singleton",
            &now_hlc,
            false,
            collector::CURRENT_SCHEMA_VERSION,
            legacy_now_payload,
        )
        .unwrap();
        mutated_doc.records.insert(
            "pref_now:singleton".to_owned(),
            model::SyncRecordEnvelope {
                kind: record_kinds::PREF_NOW.to_owned(),
                id: "singleton".to_owned(),
                schema_version: collector::CURRENT_SCHEMA_VERSION,
                hlc: now_hlc,
                deleted: false,
                deleted_at_ms: None,
                nonce_b64: n_nonce,
                ciphertext_b64: n_ct,
            },
        );
        let signed = finalize_document(
            &dek,
            mutated_doc.vault_id,
            mutated_doc.tombstone_gc_watermark_hlc,
            mutated_doc.created_at_ms,
            now_utc_ms(),
            "beta1-device".into(),
            E2eeDocumentSource::CloudSync,
            mutated_doc.key_slots,
            mutated_doc.records,
            mutated_doc.inline_blobs,
        )
        .unwrap();
        transport
            .put_document(
                serde_json::to_vec(&signed).unwrap(),
                PutCondition::Unconditional,
            )
            .await
            .unwrap();

        // Device A pulls beta.1's write: Theme/Density update cleanly while ConversationOnly,
        // window_translucency=true, and ambient_mode=Static are all preserved (M4)!
        core_a.e2ee_sync().run_now().await.unwrap();
        let snap = core_a.e2ee_sync().settings_store().get().unwrap().settings;
        assert_eq!(snap.appearance.theme, ThemeMode::Dark);
        assert_eq!(snap.appearance.list_density, ListDensity::Compact);
        assert_eq!(
            snap.appearance.fold_quoted_replies,
            QuoteFoldMode::ConversationOnly
        );
        assert!(snap.appearance.window_translucency);
        assert_eq!(snap.now.ambient_mode, NowAmbientMode::Static);
        assert_eq!(snap.now.ambient_scene, "aurora");

        // H6 convergence check: a second run_now MUST NOT tick `pref_appearance:singleton` HLC!
        let hlc_after_round1 = {
            let svc_arc = core_a.e2ee_sync().service.upgrade().unwrap();
            let svc = lock_service(&svc_arc);
            svc.storage()
                .list_e2ee_sync_records()
                .unwrap()
                .into_iter()
                .find(|r| r.record_key == "pref_appearance:singleton")
                .unwrap()
                .hlc
        };
        core_a.e2ee_sync().run_now().await.unwrap();
        let hlc_after_round2 = {
            let svc_arc = core_a.e2ee_sync().service.upgrade().unwrap();
            let svc = lock_service(&svc_arc);
            svc.storage()
                .list_e2ee_sync_records()
                .unwrap()
                .into_iter()
                .find(|r| r.record_key == "pref_appearance:singleton")
                .unwrap()
                .hlc
        };
        assert_eq!(
            hlc_after_round1, hlc_after_round2,
            "post-apply payload_hash must match collection byte-for-byte with zero HLC churn"
        );

        // Verify an explicit `ConversationOnly -> Always` change on a second v0.10.1+ peer
        // carries `quoteFoldMode: "always"` and propagates `Always` back to `core_a`
        // (unlike a legacy beta.1 `{ foldQuotedReplies: true }` write without `quoteFoldMode`).
        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop,
        )
        .unwrap();
        core_b.e2ee_sync().save_config(make_cfg()).unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("compat-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        let b_always = SettingsPatch {
            appearance: Some(AppearanceSettings {
                fold_quoted_replies: QuoteFoldMode::Always,
                theme: ThemeMode::Dark,
                list_density: ListDensity::Compact,
                ..Default::default()
            }),
            ..Default::default()
        };
        core_b
            .e2ee_sync()
            .settings_store()
            .patch(b_always.clone())
            .unwrap();
        core_b.notify_settings_patch_dirty(&b_always);
        core_b.e2ee_sync().run_now().await.unwrap();

        core_a.e2ee_sync().run_now().await.unwrap();
        let snap_after_b = core_a.e2ee_sync().settings_store().get().unwrap().settings;
        assert_eq!(
            snap_after_b.appearance.fold_quoted_replies,
            QuoteFoldMode::Always,
            "explicit Always with quoteFoldMode='always' from v0.10.1+ must update ConversationOnly peer"
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn opaque_json_preserves_unknown_pref_fields_without_resurrecting_optional_fields_and_honours_remote_delete()
     {
        use crate::settings::{NowAmbientMode, NowArrangement, NowSettings};

        let (addr, server_task) = spawn_mock_webdav().await;
        let noop: Events = Arc::new(|_: &CoreEvent| {});
        let dir = TempDir::new().unwrap();
        let core = crate::MailxCore::open(
            dir.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop,
        )
        .unwrap();
        core.e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::Webdav {
                    url: format!("http://{addr}/dav/"),
                    remote_path: "mailx/mailx-sync.v1.json".into(),
                    username: "alice".into(),
                    password: SecretUpdate::Replace {
                        value: SecretValue::new("dav-pass".into()),
                    },
                    allow_insecure_http: true,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core.e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("opaque-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        let transport = WebDavTransport::new(
            &format!("http://{addr}/dav/"),
            "mailx/mailx-sync.v1.json",
            "alice".into(),
            Some(SecretValue::new("dav-pass".into())),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        let raw = transport.fetch_document().await.unwrap().unwrap();
        let mut doc: SyncDocument = serde_json::from_slice(&raw.bytes).unwrap();
        let dek = unwrap_dek_with_passphrase(
            &doc.vault_id,
            doc.format_version,
            &doc.key_slots,
            "opaque-pass",
        )
        .unwrap();

        let push_now_json = |base_doc: &SyncDocument, hlc: &str, json_val: &serde_json::Value| {
            let mut next = base_doc.clone();
            let plain = serde_json::to_vec(json_val).unwrap();
            let (nonce_b64, ciphertext_b64) = crypto::encrypt_record(
                &dek,
                &next.vault_id,
                "pref_now:singleton",
                record_kinds::PREF_NOW,
                "singleton",
                hlc,
                false,
                collector::CURRENT_SCHEMA_VERSION,
                &plain,
            )
            .unwrap();
            next.records.insert(
                "pref_now:singleton".to_owned(),
                model::SyncRecordEnvelope {
                    kind: record_kinds::PREF_NOW.to_owned(),
                    id: "singleton".to_owned(),
                    schema_version: collector::CURRENT_SCHEMA_VERSION,
                    hlc: hlc.to_owned(),
                    deleted: false,
                    deleted_at_ms: None,
                    nonce_b64,
                    ciphertext_b64,
                },
            );
            finalize_document(
                &dek,
                next.vault_id,
                next.tombstone_gc_watermark_hlc,
                next.created_at_ms,
                now_utc_ms(),
                "future-device".into(),
                E2eeDocumentSource::CloudSync,
                next.key_slots,
                next.records,
                next.inline_blobs,
            )
            .unwrap()
        };

        // 1. Remote future client writes unknown `"futureWidgetDensity": 42` + optional
        //    `skip_serializing_if` field `ambientScene: "aurora"`.
        let with_unknown = serde_json::json!({
            "arrangement": "auto",
            "order": [],
            "hidden": [],
            "ambientMode": "full",
            "ambientScene": "aurora",
            "futureWidgetDensity": 42
        });
        let hlc_remote_1 =
            HlcTimestamp::tick(&HlcTimestamp::zero(), now_utc_ms() + 1_000, "future").encode();
        doc = push_now_json(&doc, &hlc_remote_1, &with_unknown);
        transport
            .put_document(
                serde_json::to_vec(&doc).unwrap(),
                PutCondition::Unconditional,
            )
            .await
            .unwrap();

        core.e2ee_sync().run_now().await.unwrap();
        assert_eq!(
            core.e2ee_sync()
                .settings_store()
                .get()
                .unwrap()
                .settings
                .now
                .ambient_scene,
            "aurora"
        );

        // 2. Local device clears `skip_serializing_if` field `ambientScene = ""` and changes
        //    arrangement -> pushed payload MUST preserve `futureWidgetDensity: 42` AND NOT
        //    resurrect `ambientScene: "aurora"` (C1)!
        let clear_patch = SettingsPatch {
            now: Some(NowSettings {
                arrangement: NowArrangement::Fixed,
                ambient_mode: NowAmbientMode::Full,
                ambient_scene: String::new(),
                ..Default::default()
            }),
            ..Default::default()
        };
        core.e2ee_sync()
            .settings_store()
            .patch(clear_patch.clone())
            .unwrap();
        core.notify_settings_patch_dirty(&clear_patch);
        core.e2ee_sync().run_now().await.unwrap();

        let after_local_raw = transport.fetch_document().await.unwrap().unwrap();
        let after_local_doc: SyncDocument = serde_json::from_slice(&after_local_raw.bytes).unwrap();
        let env = after_local_doc.records.get("pref_now:singleton").unwrap();
        let plain = crypto::decrypt_record(
            &dek,
            &after_local_doc.vault_id,
            "pref_now:singleton",
            &env.kind,
            &env.id,
            &env.hlc,
            env.deleted,
            env.schema_version,
            &env.nonce_b64,
            &env.ciphertext_b64,
        )
        .unwrap();
        let pushed_val: serde_json::Value = serde_json::from_slice(&plain).unwrap();
        assert_eq!(pushed_val["futureWidgetDensity"], 42);
        assert!(
            pushed_val.get("ambientScene").is_none(),
            "cleared skip_serializing_if field must not resurrect via opaque map: {pushed_val}"
        );

        // 3. Remote future client later removes `futureWidgetDensity` -> local opaque map MUST replace wholesale (M3).
        let without_unknown = serde_json::json!({
            "arrangement": "auto",
            "order": [],
            "hidden": [],
            "ambientMode": "static"
        });
        let prev_hlc = HlcTimestamp::parse(&env.hlc).unwrap();
        let hlc_remote_2 = HlcTimestamp::tick(&prev_hlc, now_utc_ms() + 3_000, "future").encode();
        let doc2 = push_now_json(&after_local_doc, &hlc_remote_2, &without_unknown);
        transport
            .put_document(
                serde_json::to_vec(&doc2).unwrap(),
                PutCondition::Unconditional,
            )
            .await
            .unwrap();
        core.e2ee_sync().run_now().await.unwrap();

        let edit2_patch = SettingsPatch {
            now: Some(NowSettings {
                arrangement: NowArrangement::Fixed,
                ambient_mode: NowAmbientMode::Static,
                ..Default::default()
            }),
            ..Default::default()
        };
        core.e2ee_sync()
            .settings_store()
            .patch(edit2_patch.clone())
            .unwrap();
        core.notify_settings_patch_dirty(&edit2_patch);
        core.e2ee_sync().run_now().await.unwrap();

        let after_del_raw = transport.fetch_document().await.unwrap().unwrap();
        let after_del_doc: SyncDocument = serde_json::from_slice(&after_del_raw.bytes).unwrap();
        let env2 = after_del_doc.records.get("pref_now:singleton").unwrap();
        let plain2 = crypto::decrypt_record(
            &dek,
            &after_del_doc.vault_id,
            "pref_now:singleton",
            &env2.kind,
            &env2.id,
            &env2.hlc,
            env2.deleted,
            env2.schema_version,
            &env2.nonce_b64,
            &env2.ciphertext_b64,
        )
        .unwrap();
        let pushed_val2: serde_json::Value = serde_json::from_slice(&plain2).unwrap();
        assert!(
            pushed_val2.get("futureWidgetDensity").is_none(),
            "deleted remote unknown field must not survive wholesale replacement: {pushed_val2}"
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn fail_closed_prevalidation_aborts_corrupt_record_without_mutating_local_state() {
        let (addr, server_task) = spawn_mock_webdav().await;
        let noop: Events = Arc::new(|_: &CoreEvent| {});
        let make_cfg = || E2eeSyncConfigInput {
            backend: Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            }),
            categories: model::E2eeSyncCategories::default(),
            auto_sync: false,
            route: ServiceRoute::Direct,
            route_password: SecretUpdate::Keep,
        };

        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop.clone(),
        )
        .unwrap();
        core_a
            .create_account(make_imap_account_request(
                "atomic@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        core_a.e2ee_sync().save_config(make_cfg()).unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("atomic-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        // Corrupt `pref_appearance:singleton` inside an otherwise validly encrypted & MAC'd doc
        // that also contains a valid `account` record.
        let transport = WebDavTransport::new(
            &format!("http://{addr}/dav/"),
            "mailx/mailx-sync.v1.json",
            "alice".into(),
            Some(SecretValue::new("dav-pass".into())),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        let raw = transport.fetch_document().await.unwrap().unwrap();
        let mut doc: SyncDocument = serde_json::from_slice(&raw.bytes).unwrap();
        let dek = unwrap_dek_with_passphrase(
            &doc.vault_id,
            doc.format_version,
            &doc.key_slots,
            "atomic-pass",
        )
        .unwrap();
        let bad_hlc = "9999999999999-0001-corrupt".to_owned();
        let (nonce_b64, ciphertext_b64) = crypto::encrypt_record(
            &dek,
            &doc.vault_id,
            "pref_appearance:singleton",
            record_kinds::PREF_APPEARANCE,
            "singleton",
            &bad_hlc,
            false,
            collector::CURRENT_SCHEMA_VERSION,
            br#"{"theme": 99999}"#,
        )
        .unwrap();
        doc.records.insert(
            "pref_appearance:singleton".to_owned(),
            model::SyncRecordEnvelope {
                kind: record_kinds::PREF_APPEARANCE.to_owned(),
                id: "singleton".to_owned(),
                schema_version: collector::CURRENT_SCHEMA_VERSION,
                hlc: bad_hlc,
                deleted: false,
                deleted_at_ms: None,
                nonce_b64,
                ciphertext_b64,
            },
        );
        let signed = finalize_document(
            &dek,
            doc.vault_id,
            doc.tombstone_gc_watermark_hlc,
            doc.created_at_ms,
            now_utc_ms(),
            "corrupt-dev".into(),
            E2eeDocumentSource::CloudSync,
            doc.key_slots,
            doc.records,
            doc.inline_blobs,
        )
        .unwrap();
        transport
            .put_document(
                serde_json::to_vec(&signed).unwrap(),
                PutCondition::Unconditional,
            )
            .await
            .unwrap();

        // Device B attempts unlock+sync -> MUST fail with SyncCorruptData and leave local accounts empty!
        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop,
        )
        .unwrap();
        core_b.e2ee_sync().save_config(make_cfg()).unwrap();
        let err = core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("atomic-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::SyncCorruptData);
        assert!(
            core_b.accounts().unwrap().list().unwrap().is_empty(),
            "Fail-Closed pre-validation must prevent partial account creation when another record is corrupt"
        );
        {
            let svc_arc = core_b.e2ee_sync().service.upgrade().unwrap();
            let svc = lock_service(&svc_arc);
            assert!(
                svc.storage().list_e2ee_sync_records().unwrap().is_empty(),
                "Fail-Closed abort must not leave half-written e2ee_sync_records"
            );
        }

        server_task.abort();
    }

    #[tokio::test]
    async fn tombstoned_oauth_account_excluded_from_attention_and_readd_rebinds_cleanly() {
        let (addr, server_task) = spawn_mock_webdav().await;
        let noop: Events = Arc::new(|_: &CoreEvent| {});
        let make_cfg = || E2eeSyncConfigInput {
            backend: Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            }),
            categories: model::E2eeSyncCategories::default(),
            auto_sync: false,
            route: ServiceRoute::Direct,
            route_password: SecretUpdate::Keep,
        };
        let make_oauth_payload = |id: &str| crate::storage::e2ee_sync::SyncedAccountPayload {
            id: id.to_owned(),
            display_name: "Outlook".into(),
            color: Some("#0078d4".into()),
            sender_name: Some("Alice".into()),
            use_provider_icon: true,
            icon: None,
            icon_blob_size: None,
            sync_window: None,
            sync_interval: None,
            email_address: "alice@outlook.com".into(),
            provider_id: Some("microsoft-personal".into()),
            reply_to: None,
            bcc: Vec::new(),
            connection: MailConnection::ImapSmtp {
                imap: ConnectionConfig {
                    host: "outlook.office365.com".into(),
                    port: 993,
                    tls: TlsMode::Implicit,
                    username: "alice@outlook.com".into(),
                    trusted_certificate: None,
                },
                smtp: ConnectionConfig {
                    host: "smtp.office365.com".into(),
                    port: 587,
                    tls: TlsMode::StartTls,
                    username: "alice@outlook.com".into(),
                    trusted_certificate: None,
                },
            },
            shared_password: false,
            oauth_binding: Some(crate::auth::GrantBinding {
                provider_id: "microsoft-personal".into(),
                issuer: "https://login.microsoftonline.com/consumers/v2.0".into(),
                client_registration_id: "ms-client".into(),
                client_id: "ms-client-id".into(),
                subject: "sub-alice".into(),
                mailbox: "alice@outlook.com".into(),
                grant_id: format!("grant-{id}"),
                generation: 1,
                resource: None,
                scopes: vec!["offline_access".into()],
            }),
            route: RouteConfig::Direct,
            has_dangerous_connection: false,
            certificate_pins_synced: true,
        };

        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop.clone(),
        )
        .unwrap();
        let oauth_id_1 = Uuid::new_v4().to_string();
        core_a
            .accounts()
            .unwrap()
            .storage_mut()
            .apply_synced_account(&make_oauth_payload(&oauth_id_1), &now_rfc3339())
            .unwrap();
        core_a.e2ee_sync().save_config(make_cfg()).unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("oauth-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        // Device B joins -> receives Outlook account without refresh token -> shows up in attention lists.
        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop,
        )
        .unwrap();
        core_b.e2ee_sync().save_config(make_cfg()).unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("oauth-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        let st_b1 = core_b.e2ee_sync().status().unwrap();
        assert_eq!(st_b1.accounts_needing_oauth_ids, vec![oauth_id_1.clone()]);
        assert_eq!(st_b1.accounts_needing_oauth.len(), 1);

        // Device A deletes Outlook account and syncs tombstone -> Device B keeps local mailbox data
        // but EXCLUDES the tombstoned account from `accounts_needing_oauth` and `accounts_needing_oauth_ids`.
        let rev_a = core_a
            .accounts()
            .unwrap()
            .get(&oauth_id_1)
            .unwrap()
            .revision;
        core_a
            .remove_account(RemoveAccountRequest {
                account_id: oauth_id_1.clone(),
                expected_revision: rev_a,
                confirm_authoritative_destroy: false,
            })
            .unwrap();
        core_a.e2ee_sync().run_now().await.unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();

        let st_b2 = core_b.e2ee_sync().status().unwrap();
        assert!(
            st_b2.accounts_needing_oauth.is_empty(),
            "remotely tombstoned OAuth account must be excluded from accounts_needing_oauth: {:?}",
            st_b2.accounts_needing_oauth
        );
        assert!(st_b2.accounts_needing_oauth_ids.is_empty());
        assert_eq!(core_b.accounts().unwrap().list().unwrap().len(), 1);

        // Device A re-adds the same Outlook email under a brand-new UUID and syncs ->
        // Device B rebinds cleanly via `account_id_aliases` without creating a duplicate local account!
        let oauth_id_2 = Uuid::new_v4().to_string();
        core_a
            .accounts()
            .unwrap()
            .storage_mut()
            .apply_synced_account(&make_oauth_payload(&oauth_id_2), &now_rfc3339())
            .unwrap();
        core_a
            .e2ee_sync()
            .notify_local_dirty(record_kinds::ACCOUNT, &oauth_id_2, false);
        core_a.e2ee_sync().run_now().await.unwrap();

        core_b.e2ee_sync().run_now().await.unwrap();
        assert_eq!(
            core_b.accounts().unwrap().list().unwrap().len(),
            1,
            "re-adding a previously tombstoned account must rebind local UUID instead of duplicating"
        );
        let st_b3 = core_b.e2ee_sync().status().unwrap();
        assert_eq!(
            st_b3.accounts_needing_oauth_ids,
            vec![oauth_id_1.clone()],
            "rebound live account must reappear in accounts_needing_oauth_ids with its local account ID"
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn e2ee_sync_emits_zero_pii_failure_and_recovery_diagnostics() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        type StoredDoc = Arc<Mutex<Option<(u64, Vec<u8>)>>>;
        let fail_with_429 = Arc::new(Mutex::new(false));
        let stored: StoredDoc = Arc::new(Mutex::new(None));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let fail_bg = fail_with_429.clone();
        let stored_bg = stored.clone();
        let server_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let fail = fail_bg.clone();
                let stored = stored_bg.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let head = String::from_utf8_lossy(&buf[..pos]);
                            for line in head.lines().skip(1) {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = header_end else { return };
                    if *fail.lock().unwrap() {
                        let _ = sock
                            .write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 30\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                            .await;
                        return;
                    }
                    let head_str = String::from_utf8_lossy(&buf[..end]);
                    let method = head_str
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().next())
                        .unwrap_or("GET");
                    let body = &buf[end..buf.len().min(end + content_len)];
                    match method {
                        "PUT" => {
                            let ver = {
                                let mut g = stored.lock().unwrap();
                                let next = g.as_ref().map(|(v, _)| v + 1).unwrap_or(1);
                                *g = Some((next, body.to_vec()));
                                next
                            };
                            let _ = sock
                                .write_all(
                                    format!("HTTP/1.1 201 Created\r\nETag: \"v{ver}\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                                        .as_bytes(),
                                )
                                .await;
                        }
                        "GET" => {
                            let data = stored.lock().unwrap().clone();
                            match data {
                                Some((ver, bytes)) => {
                                    let _ = sock
                                        .write_all(
                                            format!("HTTP/1.1 200 OK\r\nETag: \"v{ver}\"\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", bytes.len())
                                                .as_bytes(),
                                        )
                                        .await;
                                    let _ = sock.write_all(&bytes).await;
                                }
                                None => {
                                    let _ = sock
                                        .write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                                        .await;
                                }
                            }
                        }
                        _ => {
                            let _ = sock
                                .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                                .await;
                        }
                    }
                });
            }
        });

        let dir = TempDir::new().unwrap();
        let core = crate::MailxCore::open(
            dir.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        )
        .unwrap();
        let captured: Arc<Mutex<Vec<DiagnosticEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let cap_bg = captured.clone();
        core.accounts()
            .unwrap()
            .set_diagnostics(Some(Arc::new(move |ev| {
                cap_bg.lock().unwrap().push(ev);
            })));

        core.e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::Webdav {
                    url: format!("http://{addr}/dav/"),
                    remote_path: "mailx/mailx-sync.v1.json".into(),
                    username: "secret-user@example.test".into(),
                    password: SecretUpdate::Replace {
                        value: SecretValue::new("secret-pw".into()),
                    },
                    allow_insecure_http: true,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core.e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("diag-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        *fail_with_429.lock().unwrap() = true;
        let err = core.e2ee_sync().run_now().await.unwrap_err();
        assert_eq!(err.code, ErrorCode::SyncRateLimited);

        *fail_with_429.lock().unwrap() = false;
        core.e2ee_sync().run_now().await.unwrap();

        let events = captured.lock().unwrap().clone();
        assert!(
            events.iter().any(|ev| matches!(
                ev,
                DiagnosticEvent::E2eeSyncFailure {
                    backend: Some(E2eeDiagnosticBackend::Webdav),
                    operation: E2eeSyncOperation::ManualSync,
                    code: ErrorCode::SyncRateLimited,
                    ..
                }
            )),
            "expected E2eeSyncFailure(SyncRateLimited), got {events:?}"
        );
        assert!(
            events.iter().any(|ev| matches!(
                ev,
                DiagnosticEvent::E2eeSyncRecovery {
                    backend: E2eeDiagnosticBackend::Webdav,
                    operation: E2eeSyncOperation::ManualSync,
                    ..
                }
            )),
            "expected E2eeSyncRecovery, got {events:?}"
        );
        let serialized = serde_json::to_string(&events).unwrap();
        assert!(!serialized.contains("secret-user"));
        assert!(!serialized.contains("secret-pw"));
        assert!(!serialized.contains("127.0.0.1"));
        assert!(!serialized.contains("mailx-sync"));

        server_task.abort();
    }

    #[tokio::test]
    async fn future_string_enum_falls_back_while_invalid_domain_and_pgp_secret_fail_closed() {
        use crate::settings::{
            AppIcon, AppearanceSettings, QuoteFoldMode, SettingsPatch, SyncWindow, ThemeMode,
        };

        let (addr, server_task) = spawn_mock_webdav().await;
        let noop: Events = Arc::new(|_: &CoreEvent| {});
        let make_cfg = |secrets_on: bool| E2eeSyncConfigInput {
            backend: Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            }),
            categories: model::E2eeSyncCategories {
                secrets: secrets_on,
                openpgp: true,
                ..model::E2eeSyncCategories::default()
            },
            auto_sync: false,
            route: ServiceRoute::Direct,
            route_password: SecretUpdate::Keep,
        };

        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop.clone(),
        )
        .unwrap();
        core_a
            .create_account(make_imap_account_request(
                "future-enum@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        core_a.e2ee_sync().save_config(make_cfg(true)).unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("enum-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        let transport = WebDavTransport::new(
            &format!("http://{addr}/dav/"),
            "mailx/mailx-sync.v1.json",
            "alice".into(),
            Some(SecretValue::new("dav-pass".into())),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        let raw = transport.fetch_document().await.unwrap().unwrap();
        let base_doc: SyncDocument = serde_json::from_slice(&raw.bytes).unwrap();
        let dek = unwrap_dek_with_passphrase(
            &base_doc.vault_id,
            base_doc.format_version,
            &base_doc.key_slots,
            "enum-pass",
        )
        .unwrap();

        let push_modified =
            |mut doc: SyncDocument, key: &str, kind: &str, id: &str, hlc: &str, payload: &[u8]| {
                let (nonce_b64, ciphertext_b64) = crypto::encrypt_record(
                    &dek,
                    &doc.vault_id,
                    key,
                    kind,
                    id,
                    hlc,
                    false,
                    collector::CURRENT_SCHEMA_VERSION,
                    payload,
                )
                .unwrap();
                doc.records.insert(
                    key.to_owned(),
                    model::SyncRecordEnvelope {
                        kind: kind.to_owned(),
                        id: id.to_owned(),
                        schema_version: collector::CURRENT_SCHEMA_VERSION,
                        hlc: hlc.to_owned(),
                        deleted: false,
                        deleted_at_ms: None,
                        nonce_b64,
                        ciphertext_b64,
                    },
                );
                finalize_document(
                    &dek,
                    doc.vault_id,
                    doc.tombstone_gc_watermark_hlc,
                    doc.created_at_ms,
                    now_utc_ms(),
                    "mut-dev".into(),
                    E2eeDocumentSource::CloudSync,
                    doc.key_slots,
                    doc.records,
                    doc.inline_blobs,
                )
                .unwrap()
            };

        // 1. Unknown future STRING enum values must fall back cleanly to local enum values
        //    without triggering SyncCorruptData, while still applying valid sibling fields.
        let future_hlc =
            HlcTimestamp::tick(&HlcTimestamp::zero(), now_utc_ms() + 1_000, "future").encode();
        let doc_future = push_modified(
            base_doc.clone(),
            "pref_appearance:singleton",
            record_kinds::PREF_APPEARANCE,
            "singleton",
            &future_hlc,
            br#"{"theme":"futureOled","appIcon":"futureNeon","foldQuotedReplies":"futureSmart","interfaceFontSize":18}"#,
        );
        let doc_future = push_modified(
            doc_future,
            "pref_mail:singleton",
            record_kinds::PREF_MAIL,
            "singleton",
            &future_hlc,
            br#"{"syncWindow":"futureYears10","autoMarkAsRead":false,"autoMarkAsReadDelaySeconds":10}"#,
        );
        let good_conn_id = Uuid::new_v4().to_string();
        let future_conn_id = Uuid::new_v4().to_string();
        let future_ai_payload = serde_json::to_vec(&serde_json::json!({
            "connections": [
                {
                    "id": good_conn_id,
                    "providerId": "openai",
                    "name": "Valid OpenAI",
                    "protocol": "openaiCompatible",
                    "baseUrl": "https://api.openai.com/v1",
                    "useProxy": false,
                    "models": [
                        {
                            "id": "gpt-5",
                            "thinking": {
                                "mode": "effort",
                                "levels": ["high", "futureSuper"]
                            }
                        }
                    ]
                },
                {
                    "id": future_conn_id,
                    "providerId": "custom",
                    "name": "Future Protocol",
                    "protocol": "futureBedrock",
                    "baseUrl": "https://bedrock.example.test/v1",
                    "useProxy": false
                }
            ],
            "defaultModel": {
                "connectionId": future_conn_id,
                "modelId": "future-model",
                "name": "Future Model",
                "contextLength": null,
                "outputLength": null
            },
            "route": {
                "kind": "proxy",
                "proxyKind": "futureQuic",
                "host": "127.0.0.1",
                "port": 1080
            }
        }))
        .unwrap();
        let doc_future = push_modified(
            doc_future,
            "pref_ai:singleton",
            record_kinds::PREF_AI,
            "singleton",
            &future_hlc,
            &future_ai_payload,
        );
        let doc_future = push_modified(
            doc_future,
            "pref_translation:singleton",
            record_kinds::PREF_TRANSLATION,
            "singleton",
            &future_hlc,
            br#"{"reasoning":{"m1":"futureSuper"},"targetLanguage":"xx-future","route":{"kind":"proxy","proxyKind":"futureQuic","host":"127.0.0.1","port":1080},"includeQuotes":true}"#,
        );
        let doc_future = push_modified(
            doc_future,
            "pref_compose:singleton",
            record_kinds::PREF_COMPOSE,
            "singleton",
            &future_hlc,
            br#"{"undoSendSeconds":120,"autoSaveContacts":true}"#,
        );
        transport
            .put_document(
                serde_json::to_vec(&doc_future).unwrap(),
                PutCondition::Unconditional,
            )
            .await
            .unwrap();

        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop.clone(),
        )
        .unwrap();
        core_b
            .e2ee_sync()
            .settings_store()
            .patch(SettingsPatch {
                appearance: Some(AppearanceSettings {
                    theme: ThemeMode::Dark,
                    app_icon: AppIcon::Light,
                    fold_quoted_replies: QuoteFoldMode::ConversationOnly,
                    ..Default::default()
                }),
                mail: Some(crate::settings::MailSettings {
                    sync_window: SyncWindow::Days90,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        core_b.e2ee_sync().save_config(make_cfg(false)).unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("enum-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        let b_settings = core_b.e2ee_sync().settings_store().get().unwrap().settings;
        assert_eq!(b_settings.appearance.theme, ThemeMode::Dark);
        assert_eq!(b_settings.appearance.app_icon, AppIcon::Light);
        assert_eq!(
            b_settings.appearance.fold_quoted_replies,
            QuoteFoldMode::ConversationOnly
        );
        assert_eq!(b_settings.appearance.interface_font_size, 18);
        assert_eq!(b_settings.mail.sync_window, SyncWindow::Days90);
        assert!(!b_settings.mail.auto_mark_as_read);
        assert_eq!(b_settings.ai.connections.len(), 1);
        assert_eq!(b_settings.ai.connections[0].id, good_conn_id);
        assert_eq!(b_settings.ai.default_model, None);
        assert!(b_settings.translation.include_quotes);
        assert_eq!(
            b_settings
                .translation
                .reasoning
                .as_ref()
                .and_then(|m| m.get("m1")),
            Some(&crate::ai::ThinkingLevel::Default)
        );
        assert!(b_settings.compose.auto_save_contacts);
        assert_eq!(b_settings.compose.undo_send_seconds, 0);

        // 2. Out-of-range settings, non-string `::Invalid` enum, corrupt `SECRET_OPENPGP`
        //    bytes, and invalid `MAIL_CATEGORY` / `MAIL_RULE` domain payloads must ALL
        //    fail closed BEFORE creating any local account!
        let bad_cat_id = Uuid::new_v4().to_string();
        let bad_rule_id = Uuid::new_v4().to_string();
        let bad_cases: Vec<(&str, &str, &str, Vec<u8>)> = vec![
            (
                "pref_appearance:singleton",
                record_kinds::PREF_APPEARANCE,
                "singleton",
                br#"{"interfaceFontSize":999}"#.to_vec(),
            ),
            (
                "pref_appearance:singleton",
                record_kinds::PREF_APPEARANCE,
                "singleton",
                br#"{"threadOrder":99999}"#.to_vec(),
            ),
            (
                "pref_compose:singleton",
                record_kinds::PREF_COMPOSE,
                "singleton",
                br#"{"undoSendSeconds":301}"#.to_vec(),
            ),
            (
                "secret_openpgp:0123456789abcdef0123456789abcdef01234567",
                record_kinds::SECRET_OPENPGP,
                "0123456789abcdef0123456789abcdef01234567",
                serde_json::to_vec(&serde_json::json!({
                    "fingerprint": "0123456789abcdef0123456789abcdef01234567",
                    "secretKeyB64": "bm90LWEtdmFsaWQtcGdwLWtleQ=="
                }))
                .unwrap(),
            ),
            (
                "mail_category:bad-cat",
                record_kinds::MAIL_CATEGORY,
                &bad_cat_id,
                serde_json::to_vec(&serde_json::json!({
                    "id": bad_cat_id,
                    "isBuiltin": false,
                    "name": "Valid Name",
                    "icon": "folder",
                    "color": "not-a-hex-color",
                    "sortOrder": 100,
                    "enabled": true,
                    "foldInFocused": false,
                    "muteNotifications": false,
                    "autoRule": null
                }))
                .unwrap(),
            ),
            (
                "mail_rule:bad-rule",
                record_kinds::MAIL_RULE,
                &bad_rule_id,
                serde_json::to_vec(&serde_json::json!({
                    "id": bad_rule_id,
                    "name": "Rule With Empty Conditions",
                    "enabled": true,
                    "sortOrder": 0,
                    "accountId": null,
                    "matchMode": "all",
                    "conditions": [],
                    "tagIds": [],
                    "skipInbox": false,
                    "moveToFolderRemoteName": null,
                    "markRead": true,
                    "markStarred": false,
                    "muteNotification": false,
                    "moveToTrash": false,
                    "setCategory": null,
                    "stopProcessing": false,
                    "createdAt": "2027-01-01T00:00:00Z",
                    "updatedAt": "2027-01-01T00:00:00Z"
                }))
                .unwrap(),
            ),
        ];

        for (idx, (key, kind, id, payload)) in bad_cases.into_iter().enumerate() {
            let bad_hlc = HlcTimestamp::tick(
                &HlcTimestamp::zero(),
                now_utc_ms() + 5_000 + idx as u64,
                "corrupt",
            )
            .encode();
            let doc_bad = push_modified(base_doc.clone(), key, kind, id, &bad_hlc, &payload);
            transport
                .put_document(
                    serde_json::to_vec(&doc_bad).unwrap(),
                    PutCondition::Unconditional,
                )
                .await
                .unwrap();

            let dir_c = TempDir::new().unwrap();
            let core_c = crate::MailxCore::open(
                dir_c.path(),
                Arc::new(MemorySecrets::default()),
                Handle::current(),
                noop.clone(),
            )
            .unwrap();
            core_c.e2ee_sync().save_config(make_cfg(true)).unwrap();
            let err = core_c
                .e2ee_sync()
                .setup_or_unlock(E2eeSetupOrUnlockRequest {
                    passphrase: SecretValue::new("enum-pass".into()),
                    recovery_key: None,
                    confirm_merge: None,
                })
                .await
                .unwrap_err();
            assert_eq!(
                err.code,
                ErrorCode::SyncCorruptData,
                "case {idx} ({key}) must fail closed with SyncCorruptData"
            );
            assert!(
                core_c.accounts().unwrap().list().unwrap().is_empty(),
                "case {idx} ({key}) must abort BEFORE creating any local account"
            );
        }

        server_task.abort();
    }

    #[tokio::test]
    async fn compose_undo_send_60_seconds_round_trips_across_e2ee_sync() {
        use crate::settings::{ComposeSettings, SettingsPatch};

        let (addr, server_task) = spawn_mock_webdav().await;
        let noop: Events = Arc::new(|_: &CoreEvent| {});
        let make_cfg = || E2eeSyncConfigInput {
            backend: Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            }),
            categories: model::E2eeSyncCategories::default(),
            auto_sync: false,
            route: ServiceRoute::Direct,
            route_password: SecretUpdate::Keep,
        };

        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop.clone(),
        )
        .unwrap();
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(SettingsPatch {
                compose: Some(ComposeSettings {
                    undo_send_seconds: 60,
                    auto_save_contacts: true,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        core_a.e2ee_sync().save_config(make_cfg()).unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("undo60-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop.clone(),
        )
        .unwrap();
        core_b.e2ee_sync().save_config(make_cfg()).unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("undo60-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        let b_settings = core_b.e2ee_sync().settings_store().get().unwrap().settings;
        assert_eq!(b_settings.compose.undo_send_seconds, 60);
        assert!(b_settings.compose.auto_save_contacts);

        let backup_pass = SecretValue::new("undo60-backup-pass".into());
        let backup_bytes = core_a
            .e2ee_sync()
            .export_backup(&backup_pass, false)
            .unwrap();
        let dir_c = TempDir::new().unwrap();
        let core_c = crate::MailxCore::open(
            dir_c.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop,
        )
        .unwrap();
        core_c
            .e2ee_sync()
            .import_backup(
                &backup_bytes,
                Some(&backup_pass),
                None,
                E2eeMergeStrategy::Merge,
            )
            .unwrap();
        let c_settings = core_c.e2ee_sync().settings_store().get().unwrap().settings;
        assert_eq!(c_settings.compose.undo_send_seconds, 60);
        assert!(c_settings.compose.auto_save_contacts);

        server_task.abort();
    }

    #[tokio::test]
    async fn previously_aliased_tombstoned_account_readded_remotely_wins_without_phantom_tombstone()
    {
        let (addr, server_task) = spawn_mock_webdav().await;
        let noop: Events = Arc::new(|_: &CoreEvent| {});
        let make_cfg = || E2eeSyncConfigInput {
            backend: Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            }),
            categories: model::E2eeSyncCategories::default(),
            auto_sync: false,
            route: ServiceRoute::Direct,
            route_password: SecretUpdate::Keep,
        };
        let make_acct = |id: &str, name: &str| crate::storage::e2ee_sync::SyncedAccountPayload {
            id: id.to_owned(),
            display_name: name.to_owned(),
            color: Some("#2563eb".into()),
            sender_name: Some("Alice".into()),
            use_provider_icon: true,
            icon: None,
            icon_blob_size: None,
            sync_window: None,
            sync_interval: None,
            email_address: "rebind@example.test".into(),
            provider_id: None,
            reply_to: None,
            bcc: Vec::new(),
            connection: MailConnection::ImapSmtp {
                imap: ConnectionConfig {
                    host: "imap.example.test".into(),
                    port: 993,
                    tls: TlsMode::Implicit,
                    username: "rebind@example.test".into(),
                    trusted_certificate: None,
                },
                smtp: ConnectionConfig {
                    host: "smtp.example.test".into(),
                    port: 465,
                    tls: TlsMode::Implicit,
                    username: "rebind@example.test".into(),
                    trusted_certificate: None,
                },
            },
            shared_password: false,
            oauth_binding: None,
            route: RouteConfig::Direct,
            has_dangerous_connection: false,
            certificate_pins_synced: true,
        };

        // Device A creates V1 and initializes vault.
        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop.clone(),
        )
        .unwrap();
        let v1_id = Uuid::new_v4().to_string();
        core_a
            .accounts()
            .unwrap()
            .storage_mut()
            .apply_synced_account(&make_acct(&v1_id, "V1 Original"), &now_rfc3339())
            .unwrap();
        core_a.e2ee_sync().save_config(make_cfg()).unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("rebind-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        // Device B ALREADY has local account L (different UUID, same dedup key) and joins with
        // PreferRemote -> establishes persisted alias `L -> V1`.
        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop,
        )
        .unwrap();
        let local_l_id = Uuid::new_v4().to_string();
        core_b
            .accounts()
            .unwrap()
            .storage_mut()
            .apply_synced_account(&make_acct(&local_l_id, "Stale Local L"), &now_rfc3339())
            .unwrap();
        core_b.e2ee_sync().save_config(make_cfg()).unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("rebind-pass".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::PreferRemote),
            })
            .await
            .unwrap();
        assert_eq!(core_b.accounts().unwrap().list().unwrap().len(), 1);
        assert_eq!(
            core_b
                .accounts()
                .unwrap()
                .get(&local_l_id)
                .unwrap()
                .display_name,
            "V1 Original"
        );

        // Device A deletes V1 (tombstone) and Device B syncs the tombstone.
        let rev_v1 = core_a.accounts().unwrap().get(&v1_id).unwrap().revision;
        core_a
            .remove_account(RemoveAccountRequest {
                account_id: v1_id.clone(),
                expected_revision: rev_v1,
                confirm_authoritative_destroy: false,
            })
            .unwrap();
        core_a.e2ee_sync().run_now().await.unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();

        // Device A re-adds the same mailbox under new UUID V2 with updated display name.
        let v2_id = Uuid::new_v4().to_string();
        core_a
            .accounts()
            .unwrap()
            .storage_mut()
            .apply_synced_account(&make_acct(&v2_id, "V2 Readded"), &now_rfc3339())
            .unwrap();
        core_a
            .e2ee_sync()
            .notify_local_dirty(record_kinds::ACCOUNT, &v2_id, false);
        core_a.e2ee_sync().run_now().await.unwrap();

        // Device B syncs -> must rebind `L -> V2`, apply "V2 Readded" onto L (NOT clobber V2
        // with stale "V1 Original"), clear `pending_rebound_accounts`, and NOT publish a phantom
        // `account:{L}` tombstone to the remote vault!
        core_b.e2ee_sync().run_now().await.unwrap();
        assert_eq!(core_b.accounts().unwrap().list().unwrap().len(), 1);
        assert_eq!(
            core_b
                .accounts()
                .unwrap()
                .get(&local_l_id)
                .unwrap()
                .display_name,
            "V2 Readded",
            "re-added remote V2 must win over stale previously-aliased tombstoned L"
        );
        {
            let svc_arc = core_b.e2ee_sync().service.upgrade().unwrap();
            let svc = lock_service(&svc_arc);
            let st = svc.storage().ensure_e2ee_sync_state().unwrap();
            assert_eq!(st.config.account_id_aliases.get(&local_l_id), Some(&v2_id));
            assert!(
                st.config.pending_rebound_accounts.is_empty(),
                "pending_rebound_accounts must clear once V2 is applied"
            );
        }

        let transport = WebDavTransport::new(
            &format!("http://{addr}/dav/"),
            "mailx/mailx-sync.v1.json",
            "alice".into(),
            Some(SecretValue::new("dav-pass".into())),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        let raw = transport.fetch_document().await.unwrap().unwrap();
        let doc: SyncDocument = serde_json::from_slice(&raw.bytes).unwrap();
        assert!(
            !doc.records.contains_key(&format!("account:{local_l_id}")),
            "rebind must never leak a phantom account:{local_l_id} tombstone into the remote vault"
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn restore_from_remote_prunes_stale_pref_opaque_fields() {
        let (addr, server_task) = spawn_mock_webdav().await;
        let noop: Events = Arc::new(|_: &CoreEvent| {});
        let dir = TempDir::new().unwrap();
        let core = crate::MailxCore::open(
            dir.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop,
        )
        .unwrap();
        core.e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::Webdav {
                    url: format!("http://{addr}/dav/"),
                    remote_path: "mailx/mailx-sync.v1.json".into(),
                    username: "alice".into(),
                    password: SecretUpdate::Replace {
                        value: SecretValue::new("dav-pass".into()),
                    },
                    allow_insecure_http: true,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core.e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("restore-opaque-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        // Remove `pref_now:singleton` from remote vault while keeping a stale local opaque entry.
        let transport = WebDavTransport::new(
            &format!("http://{addr}/dav/"),
            "mailx/mailx-sync.v1.json",
            "alice".into(),
            Some(SecretValue::new("dav-pass".into())),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        let raw = transport.fetch_document().await.unwrap().unwrap();
        let mut doc: SyncDocument = serde_json::from_slice(&raw.bytes).unwrap();
        let dek = unwrap_dek_with_passphrase(
            &doc.vault_id,
            doc.format_version,
            &doc.key_slots,
            "restore-opaque-pass",
        )
        .unwrap();
        doc.records.remove("pref_now:singleton");
        let signed = finalize_document(
            &dek,
            doc.vault_id,
            doc.tombstone_gc_watermark_hlc,
            doc.created_at_ms,
            now_utc_ms(),
            "remote-dev".into(),
            E2eeDocumentSource::CloudSync,
            doc.key_slots,
            doc.records,
            doc.inline_blobs,
        )
        .unwrap();
        transport
            .put_document(
                serde_json::to_vec(&signed).unwrap(),
                PutCondition::Unconditional,
            )
            .await
            .unwrap();

        {
            let svc_arc = core.e2ee_sync().service.upgrade().unwrap();
            let svc = lock_service(&svc_arc);
            let mut st = svc.storage().ensure_e2ee_sync_state().unwrap();
            st.config.pref_opaque_fields.insert(
                "pref_now:singleton".to_owned(),
                serde_json::json!({ "staleFutureKey": 1 }),
            );
            svc.storage().save_e2ee_sync_state(&st).unwrap();
        }

        core.e2ee_sync().restore_from_remote().await.unwrap();
        {
            let svc_arc = core.e2ee_sync().service.upgrade().unwrap();
            let svc = lock_service(&svc_arc);
            let st = svc.storage().ensure_e2ee_sync_state().unwrap();
            assert!(
                !st.config
                    .pref_opaque_fields
                    .contains_key("pref_now:singleton"),
                "restore_from_remote must prune stale pref_opaque_fields keys absent from remote"
            );
        }

        server_task.abort();
    }

    #[tokio::test]
    async fn foreground_probe_fast_path_skips_fetch_for_strong_updated_at_transport() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let info_refs_hits = Arc::new(Mutex::new(0u32));
        let upload_pack_hits = Arc::new(Mutex::new(0u32));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let refs_bg = info_refs_hits.clone();
        let up_bg = upload_pack_hits.clone();
        let head_commit = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let server_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let refs_bg = refs_bg.clone();
                let up_bg = up_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let path = first.split_whitespace().nth(1).unwrap_or("");
                    if path.contains("/info/refs?service=git-upload-pack") {
                        *refs_bg.lock().unwrap() += 1;
                        let line1 = "# service=git-upload-pack\n";
                        let line2 =
                            format!("{head_commit} refs/heads/main\0symref=HEAD:refs/heads/main\n");
                        let body = format!(
                            "{:04x}{line1}0000{:04x}{line2}0000",
                            line1.len() + 4,
                            line2.len() + 4
                        );
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/x-git-upload-pack-advertisement\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else if path.contains("/git-upload-pack") {
                        *up_bg.lock().unwrap() += 1;
                        let _ = sock
                            .write_all(b"HTTP/1.1 500 Internal Server Error\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                            .await;
                    } else {
                        let _ = sock
                            .write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                            .await;
                    }
                });
            }
        });

        let dir = TempDir::new().unwrap();
        let core = crate::MailxCore::open(
            dir.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        )
        .unwrap();
        core.e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::Cnb {
                    server_url: format!("http://{addr}"),
                    repo: "alice/mailx-sync".into(),
                    file_path: "mailx/mailx-sync.v1.json".into(),
                    token: SecretUpdate::Replace {
                        value: SecretValue::new("cnb-tok".into()),
                    },
                    allow_insecure_http: true,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: true,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        // Seed an unlocked vault state whose `last_remote_etag` is a blob OID (as stored by
        // `GitSmartHttpTransport::fetch_document` / `put_document`) and `last_remote_updated_at`
        // matches the current remote `refs/heads/main` commit OID.
        let dek = crypto::VaultDek::generate().unwrap();
        let vault_id = Uuid::new_v4().to_string();
        core.e2ee_sync()
            .secrets
            .set(
                &dek_secret_key(&vault_id),
                &SecretValue::new(dek.to_secret_string().to_string()),
            )
            .unwrap();
        {
            let svc_arc = core.e2ee_sync().service.upgrade().unwrap();
            let svc = lock_service(&svc_arc);
            let mut st = svc.storage().ensure_e2ee_sync_state().unwrap();
            st.vault_id = Some(vault_id);
            st.last_remote_etag = Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned());
            st.last_remote_updated_at = Some(head_commit.to_owned());
            st.last_sync_at = Some(now_rfc3339());
            svc.storage().save_e2ee_sync_state(&st).unwrap();
        }

        core.e2ee_sync()
            .run_sync_internal_locked(
                false,
                E2eeMergeStrategy::Merge,
                false,
                E2eeSyncOperation::Probe,
            )
            .await
            .unwrap();
        assert_eq!(*info_refs_hits.lock().unwrap(), 1);
        assert_eq!(
            *upload_pack_hits.lock().unwrap(),
            0,
            "CNB/GitSmartHttp ForegroundProbe must short-circuit via commit OID without running git-upload-pack"
        );

        server_task.abort();
    }

    #[tokio::test]
    async fn pref_struct_field_order_matches_v010_and_upgrade_produces_zero_retick_or_push() {
        use crate::settings::{AppearanceSettings, QuoteFoldMode, SettingsPatch};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        type StoredDoc = Arc<Mutex<Option<(u64, Vec<u8>)>>>;
        let stored: StoredDoc = Arc::new(Mutex::new(None));
        let put_count = Arc::new(Mutex::new(0u32));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stored_bg = stored.clone();
        let put_bg = put_count.clone();
        let server_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let stored = stored_bg.clone();
                let put_bg = put_bg.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let head = String::from_utf8_lossy(&buf[..pos]);
                            for line in head.lines().skip(1) {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = header_end else { return };
                    let head_str = String::from_utf8_lossy(&buf[..end]);
                    let method = head_str
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().next())
                        .unwrap_or("GET");
                    let body = &buf[end..buf.len().min(end + content_len)];
                    match method {
                        "PUT" => {
                            *put_bg.lock().unwrap() += 1;
                            let ver = {
                                let mut g = stored.lock().unwrap();
                                let next = g.as_ref().map(|(v, _)| v + 1).unwrap_or(1);
                                *g = Some((next, body.to_vec()));
                                next
                            };
                            let _ = sock
                                .write_all(
                                    format!("HTTP/1.1 201 Created\r\nETag: \"v{ver}\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                                        .as_bytes(),
                                )
                                .await;
                        }
                        "GET" => {
                            let data = stored.lock().unwrap().clone();
                            match data {
                                Some((ver, bytes)) => {
                                    let _ = sock
                                        .write_all(
                                            format!("HTTP/1.1 200 OK\r\nETag: \"v{ver}\"\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", bytes.len())
                                                .as_bytes(),
                                        )
                                        .await;
                                    let _ = sock.write_all(&bytes).await;
                                }
                                None => {
                                    let _ = sock
                                        .write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                                        .await;
                                }
                            }
                        }
                        _ => {
                            let _ = sock
                                .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                                .await;
                        }
                    }
                });
            }
        });

        let dir = TempDir::new().unwrap();
        let core = crate::MailxCore::open(
            dir.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        )
        .unwrap();
        core.e2ee_sync()
            .settings_store()
            .patch(SettingsPatch {
                appearance: Some(AppearanceSettings {
                    fold_quoted_replies: QuoteFoldMode::ConversationOnly,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        core.e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: Some(E2eeBackendConfigInput::Webdav {
                    url: format!("http://{addr}/dav/"),
                    remote_path: "mailx/mailx-sync.v1.json".into(),
                    username: "alice".into(),
                    password: SecretUpdate::Replace {
                        value: SecretValue::new("dav-pass".into()),
                    },
                    allow_insecure_http: true,
                    trusted_certificate: None,
                }),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core.e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("order-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        // 1. Verify ConversationOnly `pref_appearance`, `pref_mail`, and `pref_now` wire bytes
        //    match v0.10.0 direct struct serialization BYTE-FOR-BYTE (zero v0.10.0 HLC echo!).
        let doc_bytes = stored.lock().unwrap().clone().unwrap().1;
        let doc: SyncDocument = serde_json::from_slice(&doc_bytes).unwrap();
        let dek = unwrap_dek_with_passphrase(
            &doc.vault_id,
            doc.format_version,
            &doc.key_slots,
            "order-pass",
        )
        .unwrap();
        let cur_settings = core.e2ee_sync().settings_store().get().unwrap().settings;
        let decrypt = |key: &str| {
            let env = doc.records.get(key).unwrap();
            crypto::decrypt_record(
                &dek,
                &doc.vault_id,
                key,
                &env.kind,
                &env.id,
                &env.hlc,
                env.deleted,
                env.schema_version,
                &env.nonce_b64,
                &env.ciphertext_b64,
            )
            .unwrap()
        };
        let app_bytes = decrypt("pref_appearance:singleton");
        let app_json: serde_json::Value = serde_json::from_slice(&app_bytes).unwrap();
        assert_eq!(app_json["foldQuotedReplies"], serde_json::Value::Bool(true));
        assert_eq!(app_json["quoteFoldMode"], "conversationOnly");
        let mail_bytes = decrypt("pref_mail:singleton");
        let mut v010_mail = cur_settings.mail.clone();
        v010_mail.offline_window = crate::settings::OfflineWindow::Off;
        assert_eq!(
            mail_bytes.as_slice(),
            serde_json::to_vec(&v010_mail).unwrap().as_slice(),
            "pref_mail must match v0.10.0 struct-order bytes identically"
        );
        let now_bytes = decrypt("pref_now:singleton");
        assert_eq!(
            now_bytes.as_slice(),
            serde_json::to_vec(&cur_settings.now).unwrap().as_slice(),
            "pref_now must match v0.10.0 struct-order bytes identically"
        );

        // 2. Simulate an existing v0.10.0 device upgrading to v0.10.1+ whose `pref_appearance`
        //    stored `payload_hash` was computed from v0.10.0's string bytes (both
        //    `ConversationOnly` and `Always`): `run_now()` MUST produce ZERO HLC ticks and
        //    ZERO PUT requests!
        for mode in [QuoteFoldMode::ConversationOnly, QuoteFoldMode::Always] {
            let mode_patch = SettingsPatch {
                appearance: Some(AppearanceSettings {
                    fold_quoted_replies: mode,
                    ..Default::default()
                }),
                ..Default::default()
            };
            core.e2ee_sync()
                .settings_store()
                .patch(mode_patch.clone())
                .unwrap();
            core.notify_settings_patch_dirty(&mode_patch);
            core.e2ee_sync().run_now().await.unwrap();

            let (hlc_before, legacy_hash) = {
                let s_after = core.e2ee_sync().settings_store().get().unwrap().settings;
                let legacy = crypto::sha256_hex(&serde_json::to_vec(&s_after.appearance).unwrap());
                let svc_arc = core.e2ee_sync().service.upgrade().unwrap();
                let svc = lock_service(&svc_arc);
                let mut row = svc
                    .storage()
                    .list_e2ee_sync_records()
                    .unwrap()
                    .into_iter()
                    .find(|r| r.record_key == "pref_appearance:singleton")
                    .unwrap();
                let hlc = row.hlc.clone();
                row.payload_hash = Some(legacy.clone());
                row.dirty = false;
                svc.storage().upsert_e2ee_sync_record(&row).unwrap();
                (hlc, legacy)
            };
            let puts_before = *put_count.lock().unwrap();
            core.e2ee_sync().run_now().await.unwrap();
            let puts_after = *put_count.lock().unwrap();
            assert_eq!(
                puts_after, puts_before,
                "upgrading from v0.10.0 stored struct-order hash ({mode:?}) must trigger ZERO PUT requests"
            );
            let row_after = {
                let svc_arc = core.e2ee_sync().service.upgrade().unwrap();
                let svc = lock_service(&svc_arc);
                svc.storage()
                    .list_e2ee_sync_records()
                    .unwrap()
                    .into_iter()
                    .find(|r| r.record_key == "pref_appearance:singleton")
                    .unwrap()
            };
            assert_eq!(
                row_after.hlc, hlc_before,
                "upgrading from v0.10.0 legacy appearance hash ({mode:?}) must not tick HLC"
            );
            assert_ne!(
                row_after.payload_hash.as_deref(),
                Some(legacy_hash.as_str()),
                "post-sync stored hash ({mode:?}) should advance cleanly to canonical v0.10.1+ hash"
            );
        }

        server_task.abort();
    }

    #[tokio::test]
    async fn future_ai_protocol_preserves_connection_and_secret_across_multiple_syncs_and_local_edits()
     {
        let (addr, server_task) = spawn_mock_webdav().await;
        let noop: Events = Arc::new(|_: &CoreEvent| {});
        let make_cfg = || E2eeSyncConfigInput {
            backend: Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            }),
            categories: model::E2eeSyncCategories {
                secrets: true,
                ..model::E2eeSyncCategories::default()
            },
            auto_sync: false,
            route: ServiceRoute::Direct,
            route_password: SecretUpdate::Keep,
        };

        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop.clone(),
        )
        .unwrap();
        core_a.e2ee_sync().save_config(make_cfg()).unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("ai-opaque-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        let transport = WebDavTransport::new(
            &format!("http://{addr}/dav/"),
            "mailx/mailx-sync.v1.json",
            "alice".into(),
            Some(SecretValue::new("dav-pass".into())),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        let raw = transport.fetch_document().await.unwrap().unwrap();
        let mut doc: SyncDocument = serde_json::from_slice(&raw.bytes).unwrap();
        let dek = unwrap_dek_with_passphrase(
            &doc.vault_id,
            doc.format_version,
            &doc.key_slots,
            "ai-opaque-pass",
        )
        .unwrap();

        let good_conn_id = Uuid::new_v4().to_string();
        let future_conn_id = Uuid::new_v4().to_string();
        let secret_key = format!("secret_ai:{future_conn_id}");
        let hlc_1 =
            HlcTimestamp::tick(&HlcTimestamp::zero(), now_utc_ms() + 1_000, "newer").encode();
        let ai_payload = serde_json::to_vec(&serde_json::json!({
            "connections": [
                {
                    "id": good_conn_id,
                    "providerId": "openai",
                    "name": "Known OpenAI",
                    "protocol": "openaiCompatible",
                    "baseUrl": "https://api.openai.com/v1",
                    "useProxy": false
                },
                {
                    "id": future_conn_id,
                    "providerId": "custom",
                    "name": "Future Bedrock",
                    "protocol": "futureBedrock",
                    "baseUrl": "https://bedrock.example.test/v1",
                    "useProxy": false
                }
            ],
            "defaultModel": {
                "connectionId": future_conn_id,
                "modelId": "bedrock-nova",
                "name": "Bedrock Nova",
                "contextLength": 128000,
                "outputLength": 8192
            },
            "translationModel": null,
            "route": { "kind": "inherit" }
        }))
        .unwrap();
        let (ai_n, ai_ct) = crypto::encrypt_record(
            &dek,
            &doc.vault_id,
            "pref_ai:singleton",
            record_kinds::PREF_AI,
            "singleton",
            &hlc_1,
            false,
            collector::CURRENT_SCHEMA_VERSION,
            &ai_payload,
        )
        .unwrap();
        doc.records.insert(
            "pref_ai:singleton".to_owned(),
            model::SyncRecordEnvelope {
                kind: record_kinds::PREF_AI.to_owned(),
                id: "singleton".to_owned(),
                schema_version: collector::CURRENT_SCHEMA_VERSION,
                hlc: hlc_1.clone(),
                deleted: false,
                deleted_at_ms: None,
                nonce_b64: ai_n,
                ciphertext_b64: ai_ct,
            },
        );
        let secret_payload = serde_json::to_vec(&serde_json::json!({
            "apiKey": "sk-future-bedrock-secret",
            "headersJson": null
        }))
        .unwrap();
        let (sec_n, sec_ct) = crypto::encrypt_record(
            &dek,
            &doc.vault_id,
            &secret_key,
            record_kinds::SECRET_AI,
            &future_conn_id,
            &hlc_1,
            false,
            collector::CURRENT_SCHEMA_VERSION,
            &secret_payload,
        )
        .unwrap();
        doc.records.insert(
            secret_key.clone(),
            model::SyncRecordEnvelope {
                kind: record_kinds::SECRET_AI.to_owned(),
                id: future_conn_id.clone(),
                schema_version: collector::CURRENT_SCHEMA_VERSION,
                hlc: hlc_1,
                deleted: false,
                deleted_at_ms: None,
                nonce_b64: sec_n,
                ciphertext_b64: sec_ct,
            },
        );
        let signed = finalize_document(
            &dek,
            doc.vault_id.clone(),
            doc.tombstone_gc_watermark_hlc.clone(),
            doc.created_at_ms,
            now_utc_ms(),
            "newer-device".into(),
            E2eeDocumentSource::CloudSync,
            doc.key_slots.clone(),
            doc.records.clone(),
            doc.inline_blobs.clone(),
        )
        .unwrap();
        transport
            .put_document(
                serde_json::to_vec(&signed).unwrap(),
                PutCondition::Unconditional,
            )
            .await
            .unwrap();

        // Device B joins and syncs TWICE: remote `secret_ai:{future_conn_id}` MUST stay live!
        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop,
        )
        .unwrap();
        core_b.e2ee_sync().save_config(make_cfg()).unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("ai-opaque-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();

        let after_second_raw = transport.fetch_document().await.unwrap().unwrap();
        let after_second_doc: SyncDocument =
            serde_json::from_slice(&after_second_raw.bytes).unwrap();
        let sec_env = after_second_doc
            .records
            .get(&secret_key)
            .expect("secret_ai for future protocol connection must remain in remote vault");
        assert!(
            !sec_env.deleted,
            "older client must NEVER tombstone secret_ai for an unknown-protocol AI connection"
        );
        let sec_plain = crypto::decrypt_record(
            &dek,
            &after_second_doc.vault_id,
            &secret_key,
            &sec_env.kind,
            &sec_env.id,
            &sec_env.hlc,
            sec_env.deleted,
            sec_env.schema_version,
            &sec_env.nonce_b64,
            &sec_env.ciphertext_b64,
        )
        .unwrap();
        let sec_val: serde_json::Value = serde_json::from_slice(&sec_plain).unwrap();
        assert_eq!(sec_val["apiKey"], "sk-future-bedrock-secret");

        // Now Device B locally edits AI settings (renames the known connection) and syncs a
        // THIRD time: BOTH the future-protocol connection AND its `defaultModel` AND its
        // `secret_ai` credential must survive intact in the remote vault!
        core_b
            .e2ee_sync()
            .settings_store()
            .update_ai(|ai| {
                ai.connections[0].name = "Renamed Locally".to_owned();
                Ok(())
            })
            .unwrap();
        core_b
            .e2ee_sync()
            .notify_local_dirty(record_kinds::PREF_AI, "singleton", false);
        core_b.e2ee_sync().run_now().await.unwrap();

        let after_edit_raw = transport.fetch_document().await.unwrap().unwrap();
        let after_edit_doc: SyncDocument = serde_json::from_slice(&after_edit_raw.bytes).unwrap();
        let ai_env = after_edit_doc.records.get("pref_ai:singleton").unwrap();
        let ai_plain = crypto::decrypt_record(
            &dek,
            &after_edit_doc.vault_id,
            "pref_ai:singleton",
            &ai_env.kind,
            &ai_env.id,
            &ai_env.hlc,
            ai_env.deleted,
            ai_env.schema_version,
            &ai_env.nonce_b64,
            &ai_env.ciphertext_b64,
        )
        .unwrap();
        let ai_val: serde_json::Value = serde_json::from_slice(&ai_plain).unwrap();
        let conns = ai_val["connections"].as_array().unwrap();
        assert_eq!(conns.len(), 2);
        assert_eq!(conns[0]["name"], "Renamed Locally");
        assert_eq!(conns[1]["id"], future_conn_id);
        assert_eq!(conns[1]["protocol"], "futureBedrock");
        assert_eq!(ai_val["defaultModel"]["connectionId"], future_conn_id);
        assert!(!after_edit_doc.records.get(&secret_key).unwrap().deleted);

        // Finally, newer device removes the future connection from `pref_ai:singleton` ->
        // Device B clears `ai_opaque` wholesale so it does not resurrect.
        let mut doc_removed = after_edit_doc.clone();
        let prev_hlc = HlcTimestamp::parse(&ai_env.hlc).unwrap();
        let hlc_removed = HlcTimestamp::tick(&prev_hlc, now_utc_ms() + 5_000, "newer").encode();
        let ai_only_known = serde_json::to_vec(&serde_json::json!({
            "connections": [
                {
                    "id": good_conn_id,
                    "providerId": "openai",
                    "name": "Renamed Locally",
                    "protocol": "openaiCompatible",
                    "baseUrl": "https://api.openai.com/v1",
                    "useProxy": false
                }
            ],
            "defaultModel": null,
            "translationModel": null,
            "route": { "kind": "inherit" }
        }))
        .unwrap();
        let (rn, rct) = crypto::encrypt_record(
            &dek,
            &doc_removed.vault_id,
            "pref_ai:singleton",
            record_kinds::PREF_AI,
            "singleton",
            &hlc_removed,
            false,
            collector::CURRENT_SCHEMA_VERSION,
            &ai_only_known,
        )
        .unwrap();
        doc_removed.records.insert(
            "pref_ai:singleton".to_owned(),
            model::SyncRecordEnvelope {
                kind: record_kinds::PREF_AI.to_owned(),
                id: "singleton".to_owned(),
                schema_version: collector::CURRENT_SCHEMA_VERSION,
                hlc: hlc_removed,
                deleted: false,
                deleted_at_ms: None,
                nonce_b64: rn,
                ciphertext_b64: rct,
            },
        );
        let signed_removed = finalize_document(
            &dek,
            doc_removed.vault_id,
            doc_removed.tombstone_gc_watermark_hlc,
            doc_removed.created_at_ms,
            now_utc_ms(),
            "newer-device".into(),
            E2eeDocumentSource::CloudSync,
            doc_removed.key_slots,
            doc_removed.records,
            doc_removed.inline_blobs,
        )
        .unwrap();
        transport
            .put_document(
                serde_json::to_vec(&signed_removed).unwrap(),
                PutCondition::Unconditional,
            )
            .await
            .unwrap();
        core_b.e2ee_sync().run_now().await.unwrap();
        {
            let svc_arc = core_b.e2ee_sync().service.upgrade().unwrap();
            let svc = lock_service(&svc_arc);
            let st = svc.storage().ensure_e2ee_sync_state().unwrap();
            assert!(
                st.config.ai_opaque.is_none(),
                "removing future AI connection remotely must clear local ai_opaque projection"
            );
        }

        server_task.abort();
    }

    #[tokio::test]
    async fn e2ee_sync_remaps_mail_account_archive_modes_across_distinct_device_uuids() {
        let (addr, server_task) = spawn_mock_webdav().await;
        let noop_events: Events = Arc::new(|_: &CoreEvent| {});
        let webdav_backend = || {
            Some(E2eeBackendConfigInput::Webdav {
                url: format!("http://{addr}/dav/"),
                remote_path: "mailx/mailx-sync.v1.json".into(),
                username: "alice".into(),
                password: SecretUpdate::Replace {
                    value: SecretValue::new("dav-pass".into()),
                },
                allow_insecure_http: true,
                trusted_certificate: None,
            })
        };

        // Device A creates account with UUID `acct_a.id`, sets global Server archive mode
        // with per-account Local opt-out for `acct_a.id`, and pushes to the vault.
        let dir_a = TempDir::new().unwrap();
        let core_a = crate::MailxCore::open(
            dir_a.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop_events.clone(),
        )
        .unwrap();
        let acct_a = core_a
            .accounts()
            .unwrap()
            .create(make_imap_account_request(
                "archive-remap@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        let mut mail_a = core_a
            .e2ee_sync()
            .settings_store()
            .get()
            .unwrap()
            .settings
            .mail;
        mail_a.archive_mode = crate::settings::ArchiveMode::Server;
        mail_a
            .account_archive_modes
            .insert(acct_a.id.clone(), crate::settings::ArchiveMode::Local);
        let patch_a = SettingsPatch {
            mail: Some(mail_a),
            ..Default::default()
        };
        core_a
            .e2ee_sync()
            .settings_store()
            .patch(patch_a.clone())
            .unwrap();
        core_a.notify_settings_patch_dirty(&patch_a);

        core_a
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_a
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("archive-remap-pass".into()),
                recovery_key: None,
                confirm_merge: None,
            })
            .await
            .unwrap();

        // Device B independently creates the same mailbox (getting a distinct local UUID `acct_b.id`).
        let dir_b = TempDir::new().unwrap();
        let core_b = crate::MailxCore::open(
            dir_b.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            noop_events,
        )
        .unwrap();
        let acct_b = core_b
            .accounts()
            .unwrap()
            .create(make_imap_account_request(
                "archive-remap@example.test",
                TlsMode::Implicit,
            ))
            .unwrap();
        assert_ne!(acct_a.id, acct_b.id);

        core_b
            .e2ee_sync()
            .save_config(E2eeSyncConfigInput {
                backend: webdav_backend(),
                categories: model::E2eeSyncCategories::default(),
                auto_sync: false,
                route: ServiceRoute::Direct,
                route_password: SecretUpdate::Keep,
            })
            .unwrap();
        core_b
            .e2ee_sync()
            .setup_or_unlock(E2eeSetupOrUnlockRequest {
                passphrase: SecretValue::new("archive-remap-pass".into()),
                recovery_key: None,
                confirm_merge: Some(E2eeMergeStrategy::PreferRemote),
            })
            .await
            .unwrap();

        let mail_b = core_b
            .e2ee_sync()
            .settings_store()
            .get()
            .unwrap()
            .settings
            .mail;
        assert_eq!(mail_b.archive_mode, crate::settings::ArchiveMode::Server);
        assert_eq!(
            mail_b.account_archive_modes.get(&acct_b.id),
            Some(&crate::settings::ArchiveMode::Local),
            "Device B must remap account_archive_modes key from acct_a.id to acct_b.id"
        );
        assert!(
            !mail_b.account_archive_modes.contains_key(&acct_a.id),
            "Device B must not retain stale Device A UUID in account_archive_modes"
        );
        assert_eq!(
            core_b
                .accounts()
                .unwrap()
                .archive_policy()
                .mode_for(&acct_b.id),
            crate::settings::ArchiveMode::Local,
            "live AccountService ArchivePolicy must reflect remapped opt-out immediately"
        );

        server_task.abort();
    }
}
