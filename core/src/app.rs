//! The application service every host (desktop, later web and MCP) talks to.
//!
//! It owns the account store and the background sync workers, so account
//! changes and sync stay consistent no matter which host made the change.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::runtime::Handle;

use crate::accounts::AccountService;
use crate::accounts::outbox::SendPlan;
use crate::accounts::types::{
    Account, AccountRemoval, CreateAccountRequest, RemoveAccountRequest, UpdateAccountRouteRequest,
    UpdateConnectionRequest, UpdateProfileRequest,
};
use crate::drafts::attachments::{
    AddAttachmentRequest, AttachmentOrigin, AttachmentPolicy, InlineImage, RemoveAttachmentRequest,
};
use crate::drafts::types::{
    CreateDraftFromRequest, CreateDraftRequest, Draft, DraftOrigin, DraftSummary,
    UpdateDraftRequest,
};
use crate::error::{AppError, ErrorCode};
use crate::events::{CoreEvent, Events};
use crate::mail::{
    ContactAggregation, ContactSenderPreview, ContactSuggestion, ConversationPage, EmailDeletion,
    EmailDetail, EmailListQuery, EmailMove, EmailPage, EmailSelection, Folder,
    SavedContactAggregation, SenderRuleState, SenderRulesSnapshot,
};
use crate::secrets::SecretStore;
use crate::send::types::{
    Caller, DraftChange, DraftChanged, OutboxItem, OutboxState, QueueSendRequest,
    ResolveUnknownRequest, UnknownResolution,
};
use crate::send::{OutboxManager, SendConfig};
use crate::settings::{NetworkSettings, SettingsStore, SyncWindow};
use crate::storage::outbox::Changed;
use crate::sync::backfill::{AccountBackfillTask, BackfillControlAction};
use crate::sync::bodies::BodyManager;
use crate::sync::manager::{AccountSyncState, SyncManager};
use crate::sync::previews::PreviewManager;

mod action_items;
mod ai;

/// Single-snapshot cached body payload returned by `MailxCore::body_cache_for_model`.
pub(crate) struct ModelBodyCache {
    pub sanitized_html: Option<String>,
    pub links: Vec<String>,
    pub is_current: bool,
}
mod attachment_store;
mod attachments;
mod avatars;
mod badge;
mod bodies;
#[cfg(any(test, feature = "test-support"))]
mod body_fixture;
mod draft_bodies;
mod ews_discovery;
mod subscriptions;
pub use ews_discovery::{DiscoverEwsSettings, EwsDiscoveryStatus, EwsSettingsDiscovery};
mod flags;
mod folder_transfer;
mod folders;
mod local_files;
mod move_body;
pub use move_body::MoveBodyBinding;
mod move_recovery;
mod oauth;
mod openpgp;
mod organize;
mod overview;
mod snooze;
mod translation;
pub use oauth::{
    BeginOAuthAccount, BeginOAuthReauthorization, ConfirmOAuthMailbox, CreateOAuthAccount,
    CreateOAuthTokenAccountRequest, CreatedOAuthTokenAccount, OAuthBrowserAuthorization,
    OAuthClientCredentialsInput, OAuthClientSecretUpdate, OAuthDeviceAuthorization,
    OAuthSessionHandle, OAuthSessionRequest, OAuthSignInResult, OAuthTokenProtocolPreference,
    OAuthTokenVerificationResult, ReauthorizeOAuthTokenAccount, ResolvedOAuthMailProtocol,
    VerifyOAuthTokenAccount,
};
mod verification;
mod verification_codes;
pub use crate::sync::cadence::Activity;
pub use ai::{
    AiConnectionState, AiHeaderInput, AiService, AiState, RemoveAiModel, SaveAiConnection,
    SaveAiModel, SavedAiConnection,
};
pub use attachment_store::{
    AttachmentCopyKey, CleanupReport, DECRYPTED_RETENTION_DAYS, OPENED_ATTACHMENTS_DIR,
    OpenedAttachmentStore, REGULAR_RETENTION_DAYS, StageRequest, StagedCopy, unix_now,
};
pub use attachments::{AttachmentFile, AttachmentInfo, AttachmentSink, attachment_part_index};
pub use avatars::{AvatarImage, AvatarKind};
pub use bodies::{BodyBinding, BodyDocument, BodyLinks, RemoteImageStatus};
pub use draft_bodies::DraftBodyBinding;
pub use flags::{FlagChange, MessageFlag};
pub use local_files::{LocalFolderExportPlan, MAX_IMPORT_FILES};
pub use openpgp::{OpenPgpBodyBinding, OpenPgpLiveGuard};
pub use organize::{
    ArchiveOutcome, EmailFlagResult, FlagBatchItem, FlagBatchItemOutcome, FlagBatchOutcome,
};
pub use overview::{
    AccountMailCount, AwaitingReplyItem, CodeCandidate, DayActivity, MailOverview,
    MailOverviewQuery, NewMailOverview, OverviewActionItem, OverviewActivity, OverviewCode,
    OverviewContact, OverviewSender, OverviewSnoozes, RecentAttachment, TodayActivity,
};
pub use snooze::{SetAsideOutcome, SnoozeOutcome};
pub use translation::{
    TranslationCacheStats, TranslationInfo, TranslationKeyState, TranslationProxyPasswordState,
    TranslationStatus, TranslationTest,
};
pub use verification::{
    AccountConnectionVerification, CancelConnectionVerification, CancelDraftVerification,
    ConnectionVerificationCode, ConnectionVerificationStage, ConnectionVerificationStatus,
    DraftConnectionVerification, ProtocolVerification, VerifyAccountConnection,
    VerifyDraftConnection, VerifyIdentitySmtp,
};
pub use verification_codes::{
    VerificationCodeCleanup, VerificationCodeCopyOutcome, VerificationCodeCopyPolicy,
    VerificationCodeState, VerificationCodeStatus,
};

/// Whether a password is stored for the global custom proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct NetworkProxyPasswordState {
    pub configured: bool,
}

/// How long after an accepted send the account's sync is woken once to pick
/// up the server's Sent copy (sending.md section 9.6).
const SENT_SYNC_DELAY: std::time::Duration = std::time::Duration::from_secs(10);

/// How long a deletion waits, hidden, before it reaches the server. Hosts
/// keep their undo prompt open for the same time.
pub const DELETE_UNDO_WINDOW: chrono::Duration = chrono::Duration::seconds(5);

/// How long an AI-initiated server move waits before running, matching the
/// built-in assistant's 60-second chat undo button window.
pub const AI_MOVE_UNDO_WINDOW: chrono::Duration = chrono::Duration::seconds(60);

/// Cheap to clone; every clone shares the same store and workers. Methods
/// block on the store for a short transaction and must not be called from
/// inside an async task without `spawn_blocking`.
#[derive(Clone)]
pub struct MailxCore {
    // Declared first so it runs before the other fields are dropped.
    _closing: Arc<Closing>,
    // Dropped before `service` so all pooled read-only SQLite handles close
    // while the primary writer still holds `mailx.lock`.
    readers: Arc<crate::accounts::ReadServicePool>,
    service: Arc<Mutex<AccountService>>,
    sync: Arc<SyncManager>,
    pop3: Arc<crate::sync::pop3::Pop3Manager>,
    outbox: Arc<OutboxManager>,
    bodies: Arc<BodyManager>,
    previews: Arc<PreviewManager>,
    avatars: Arc<avatars::AvatarCache>,
    images: Arc<crate::storage::image_cache::ImageCache>,
    events: Events,
    verification: Arc<verification::VerificationRegistry>,
    draft_verification: Arc<verification::VerificationRegistry>,
    ews_discovery: Arc<ews_discovery::DiscoveryRegistry>,
    archive_undo: Arc<Mutex<organize::ArchiveUndoRegistry>>,
    snooze_undo: Arc<Mutex<snooze::SnoozeUndoRegistry>>,
    set_aside_undo: Arc<Mutex<snooze::SetAsideUndoRegistry>>,
    watch_reply_undo: Arc<Mutex<snooze::WatchReplyUndoRegistry>>,
    snooze: Arc<snooze::SnoozeManager>,
    oauth_sessions: Arc<crate::accounts::oauth_sessions::SessionCoordinator>,
    translation: Arc<translation::Translations>,
    settings: Arc<std::sync::RwLock<Arc<SettingsStore>>>,
    e2ee_sync: Arc<crate::e2ee_sync::CloudSyncManager>,
    notification_codes: Arc<verification_codes::NotificationCodes>,
    folder_transfers: Arc<folder_transfer::FolderTransferRegistry>,
    mark_read_on_archive_or_delete: Arc<std::sync::atomic::AtomicBool>,
    unread_counts_main_list_only: Arc<std::sync::atomic::AtomicBool>,
    archive_policy: Arc<std::sync::RwLock<crate::settings::ArchivePolicy>>,
    rethread_notify: Arc<tokio::sync::Notify>,
}

/// Shared by every clone of a `MailxCore`. When the last clone goes, it stops
/// the background tasks, waits for them to end, then waits for blocking work
/// they handed off to let go of the store, so the data directory lock is free
/// once the core is dropped rather than whenever a straggling task finishes.
/// Every hand-off takes its store reference before spawning, so once the tasks
/// have ended no new reference can appear. Both waits are bounded.
struct Closing {
    readers: std::sync::Weak<crate::accounts::ReadServicePool>,
    service: std::sync::Weak<Mutex<AccountService>>,
    background_maintenance: tokio::task::AbortHandle,
    retired_blob_pruner: tokio::task::AbortHandle,
    sync: Arc<SyncManager>,
    pop3: Arc<crate::sync::pop3::Pop3Manager>,
    outbox: Arc<OutboxManager>,
    bodies: Arc<BodyManager>,
    previews: Arc<PreviewManager>,
    snooze: Arc<snooze::SnoozeManager>,
    e2ee_sync: Arc<crate::e2ee_sync::CloudSyncManager>,
    /// Opt-in durable WAL checkpoint executed after background tasks stop during
    /// clean host shutdown (`DesktopState::shutdown`), avoiding overhead in tests.
    checkpoint_on_drop: std::sync::atomic::AtomicBool,
    /// Where the background tasks run.
    runtime: Handle,
}

impl Closing {
    /// Whether the background tasks can make progress while this thread
    /// waits. On a current-thread runtime they only run when its thread
    /// yields, and the last clone is normally dropped on that thread (an
    /// async test), so waiting would only use up the whole deadline. The app
    /// itself runs on a multi-thread runtime.
    fn can_wait(&self) -> bool {
        let current_thread = |handle: &Handle| {
            handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread
        };
        !(current_thread(&self.runtime) && Handle::try_current().is_ok_and(|h| current_thread(&h)))
    }
}

impl Drop for Closing {
    fn drop(&mut self) {
        let mut stopped = vec![
            self.background_maintenance.clone(),
            self.retired_blob_pruner.clone(),
        ];
        self.background_maintenance.abort();
        self.retired_blob_pruner.abort();
        stopped.extend(self.sync.shutdown());
        stopped.extend(self.pop3.shutdown());
        stopped.extend(self.outbox.shutdown());
        stopped.extend(self.bodies.shutdown());
        stopped.extend(self.previews.shutdown());
        stopped.extend(self.snooze.shutdown());
        stopped.extend(self.e2ee_sync.shutdown());
        if !self.can_wait() {
            return;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let pause = || std::thread::sleep(std::time::Duration::from_millis(5));
        while !stopped.iter().all(|task| task.is_finished()) && std::time::Instant::now() < deadline
        {
            pause();
        }
        // The last `MailxCore` still holds one reference of its own to each handle.
        while (self.service.strong_count() > 1 || self.readers.strong_count() > 1)
            && std::time::Instant::now() < deadline
        {
            pause();
        }
        if self
            .checkpoint_on_drop
            .load(std::sync::atomic::Ordering::Acquire)
            && let Some(service) = self.service.upgrade()
            && let Ok(guard) = service.try_lock()
        {
            guard.checkpoint_for_shutdown();
        }
    }
}

/// Host choices for profile identity and activity spanning process restarts.
#[derive(Default)]
pub struct CoreOpenOptions {
    /// Require an existing database prepared by [`crate::initialize_bound_database`].
    pub database_binding: Option<uuid::Uuid>,
    /// Keep blank drafts last edited at or after this time for surviving editors.
    pub retain_blank_drafts_since: Option<chrono::DateTime<chrono::Utc>>,
    /// Hold queued mail until the host commits startup and calls [`MailxCore::cancel_shutdown`].
    pub pause_sending: bool,
}

impl MailxCore {
    /// Arms a durable `synchronous = FULL` WAL truncate checkpoint when the
    /// final `MailxCore` clone is dropped after background tasks stop.
    pub fn arm_shutdown_checkpoint(&self) {
        self._closing
            .checkpoint_on_drop
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// Opens the store in `path` and starts syncing every account on `runtime`.
    /// `events` hears everything the core reports on its own: sync state
    /// changes, write-back results and new mail.
    pub fn open(
        path: &Path,
        secrets: Arc<dyn SecretStore>,
        runtime: Handle,
        events: Events,
    ) -> Result<Self, AppError> {
        Self::open_with_progress(path, secrets, runtime, events, None)
    }

    /// Opens the store like [`Self::open`], reporting per-step schema migration
    /// progress when an existing local database is being upgraded.
    pub fn open_with_progress(
        path: &Path,
        secrets: Arc<dyn SecretStore>,
        runtime: Handle,
        events: Events,
        on_migration_progress: Option<&dyn Fn(crate::MigrationProgress)>,
    ) -> Result<Self, AppError> {
        Self::open_configured(
            path,
            secrets,
            runtime,
            events,
            SendConfig::default(),
            on_migration_progress,
            CoreOpenOptions::default(),
        )
    }

    /// Open with a host's startup policy, using the normal send configuration.
    pub fn open_with_options(
        path: &Path,
        secrets: Arc<dyn SecretStore>,
        runtime: Handle,
        events: Events,
        options: CoreOpenOptions,
    ) -> Result<Self, AppError> {
        Self::open_configured(
            path,
            secrets,
            runtime,
            events,
            SendConfig::default(),
            None,
            options,
        )
    }

    /// `open` with the send queue's clock, SMTP budgets and trust store
    /// replaced; tests use it with local fakes.
    #[cfg(test)]
    pub(crate) fn open_with(
        path: &Path,
        secrets: Arc<dyn SecretStore>,
        runtime: Handle,
        events: Events,
        send: SendConfig,
    ) -> Result<Self, AppError> {
        Self::open_configured(
            path,
            secrets,
            runtime,
            events,
            send,
            None,
            CoreOpenOptions::default(),
        )
    }

    fn open_configured(
        path: &Path,
        secrets: Arc<dyn SecretStore>,
        runtime: Handle,
        events: Events,
        send: SendConfig,
        on_migration_progress: Option<&dyn Fn(crate::MigrationProgress)>,
        options: CoreOpenOptions,
    ) -> Result<Self, AppError> {
        // Create and lock the profile before touching its shared image cache.
        // On first launch the profile directory may not exist yet.
        let translation = Arc::new(translation::Translations::new(secrets.clone()));
        let diagnostics = events.diagnostics();
        let mut service = AccountService::open_with(
            path,
            secrets.clone(),
            options.database_binding,
            diagnostics.clone(),
            on_migration_progress,
        )?;
        service.set_diagnostics(diagnostics.clone());
        // Recovering malformed settings can rename files. Only do this after
        // the profile has been checked and locked.
        let report_stage = |stage: crate::diagnostics::StartupFailureStage, err: &AppError| {
            if let Some(sink) = diagnostics.as_ref() {
                sink(crate::diagnostics::DiagnosticEvent::StartupStageFailure {
                    stage,
                    code: err.code,
                    cause: Some(crate::diagnostics::StorageDiagnosticCause::from_app_error(
                        err,
                    )),
                    sqlite_extended_code: None,
                });
            }
        };
        let shared_settings = Arc::new(std::sync::RwLock::new(Arc::new(
            SettingsStore::open(path).inspect_err(|err| {
                report_stage(crate::diagnostics::StartupFailureStage::OpenSettings, err)
            })?,
        )));
        let initial_settings = shared_settings
            .read()
            .ok()
            .and_then(|s| s.get().ok())
            .map(|snap| snap.settings)
            .unwrap_or_default();
        service.set_default_route(initial_settings.network.route.clone());
        let _ =
            service.set_subject_change_threading(initial_settings.mail.subject_change_threading);
        let readers = Arc::new(
            crate::accounts::ReadServicePool::open(
                path,
                &service,
                crate::accounts::DEFAULT_READ_POOL_SIZE,
            )
            .inspect_err(|err| {
                report_stage(crate::diagnostics::StartupFailureStage::OpenReadPool, err)
            })?,
        );
        let images = Arc::new(
            crate::storage::image_cache::ImageCache::open(path).inspect_err(|err| {
                report_stage(crate::diagnostics::StartupFailureStage::OpenImageCache, err)
            })?,
        );
        let accounts = service.list().inspect_err(|err| {
            report_stage(crate::diagnostics::StartupFailureStage::LoadAccounts, err)
        })?;
        let service = Arc::new(Mutex::new(service));
        let rethread_notify = Arc::new(tokio::sync::Notify::new());
        let background_maintenance = crate::accounts::messages::spawn_background_maintenance(
            &service,
            events.clone(),
            rethread_notify.clone(),
            &runtime,
        );
        let retired_blob_pruner = crate::accounts::spawn_retired_blob_pruner(&service, &runtime);
        let bodies = Arc::new(
            BodyManager::new(&service, runtime.clone(), diagnostics)
                .with_readers(&readers)
                .with_events(events.clone()),
        );
        let previews = Arc::new(
            PreviewManager::new(&service, runtime.clone(), events.clone()).with_readers(&readers),
        );
        let snooze = Arc::new(snooze::SnoozeManager::new(
            &service,
            rethread_notify.clone(),
            Some(&readers),
            runtime.clone(),
            events.clone(),
        ));
        let sync = Arc::new(
            SyncManager::new(service.clone(), runtime.clone(), events.clone()).with_readers(
                &readers,
                rethread_notify.clone(),
                &bodies,
            ),
        );
        {
            let weak_bodies = Arc::downgrade(&bodies);
            sync.set_offline_notifier(Arc::new(move |account_id| {
                if let Some(bodies) = weak_bodies.upgrade() {
                    bodies.wake_offline(account_id);
                }
            }));
        }
        let pop3 = Arc::new(crate::sync::pop3::Pop3Manager::new(
            &service,
            runtime.clone(),
            events.clone(),
        ));
        let initial_mail = initial_settings.mail;
        bodies.seed_offline_windows(
            initial_mail.offline_window,
            accounts
                .iter()
                .filter_map(|account| account.offline_window.map(|w| (account.id.clone(), w))),
        );
        sync.set_global_sync_window(initial_mail.sync_window);
        sync.set_global_sync_interval(initial_mail.sync_interval);
        pop3.set_global_sync_interval(initial_mail.sync_interval);
        let mark_read_on_archive_or_delete = Arc::new(std::sync::atomic::AtomicBool::new(
            initial_mail.mark_read_on_archive_or_delete,
        ));
        let unread_counts_main_list_only = Arc::new(std::sync::atomic::AtomicBool::new(
            initial_mail.unread_counts_main_list_only,
        ));
        let archive_policy = {
            let svc = crate::accounts::lock_service(&service);
            svc.set_archive_policy(crate::settings::ArchivePolicy::from_mail_settings(
                &initial_mail,
            ));
            svc.archive_policy_handle()
        };
        sync.watch_for_sleep();
        let outbox = Arc::new(OutboxManager::new(
            &service,
            runtime.clone(),
            events.clone(),
            send,
        ));
        // sending.md section 9.6: shortly after a send is accepted, wake the
        // account's sync once so the server's Sent copy replaces the local
        // one. Nothing is retried or reported when it does not help.
        let weak_sync = Arc::downgrade(&sync);
        let weak_snooze = Arc::downgrade(&snooze);
        let handle = runtime.clone();
        outbox.on_accepted(move |account_id| {
            // Wake the unified reminder scheduler so any accepted watch-for-reply
            // email enters due-time tracking immediately.
            if let Some(snooze) = weak_snooze.upgrade() {
                snooze.wake();
            }
            // Push any queued `\Answered` / `$Forwarded` flag changes right away
            // without waiting for the Sent-copy sync delay (safe no-op on POP3).
            if let Some(sync) = weak_sync.upgrade() {
                sync.changes_waiting(account_id);
            }
            let (weak_sync, account_id) = (weak_sync.clone(), account_id.to_owned());
            handle.spawn(async move {
                tokio::time::sleep(SENT_SYNC_DELAY).await;
                if let Some(sync) = weak_sync.upgrade() {
                    sync.wake(&account_id);
                }
            });
        });
        // Items interrupted by the last shutdown are settled before any worker
        // looks at the queue: no body start mark means nothing reached the
        // server, so the item is queued again; with the mark it is `unknown`.
        let recovered = crate::accounts::lock_service(&service).recover_outbox(outbox.now())?;
        outbox.shared.announce(recovered);
        crate::accounts::lock_service(&service)
            .purge_blank_drafts_before(options.retain_blank_drafts_since)?;
        if options.pause_sending {
            outbox.begin_shutdown();
        }
        for account in &accounts {
            Self::start_workers(&sync, &pop3, &outbox, account);
            bodies.notify_offline(&account.id);
        }
        let reconcile_service = Arc::downgrade(&service);
        let reconcile_sync = Arc::downgrade(&sync);
        let reconcile_pop3 = Arc::downgrade(&pop3);
        let reconcile_outbox = Arc::downgrade(&outbox);
        let reconcile_bodies = Arc::downgrade(&bodies);
        let reconcile_settings_store = shared_settings.clone();
        let reconcile_settings_sync = Arc::downgrade(&sync);
        let reconcile_settings_pop3 = Arc::downgrade(&pop3);
        let reconcile_settings_bodies = Arc::downgrade(&bodies);
        let reconcile_mark_read = mark_read_on_archive_or_delete.clone();
        let reconcile_unread_main = unread_counts_main_list_only.clone();
        let reconcile_archive_policy = archive_policy.clone();
        let e2ee_sync = crate::e2ee_sync::CloudSyncManager::new(
            path,
            &service,
            shared_settings.clone(),
            secrets,
            events.clone(),
            runtime.clone(),
            rethread_notify.clone(),
            Arc::new(move |affected_ids, offline_window_only_ids| {
                let (
                    Some(reconcile_service),
                    Some(reconcile_sync),
                    Some(reconcile_pop3),
                    Some(reconcile_outbox),
                    Some(reconcile_bodies),
                ) = (
                    reconcile_service.upgrade(),
                    reconcile_sync.upgrade(),
                    reconcile_pop3.upgrade(),
                    reconcile_outbox.upgrade(),
                    reconcile_bodies.upgrade(),
                )
                else {
                    return;
                };
                // Collect affected accounts and release the `AccountService` mutex BEFORE
                // calling `start_workers`, because `SyncManager::restart` locks the same
                // non-reentrant `AccountService` mutex internally.
                let (accounts, offline_only_accounts): (Vec<Account>, Vec<Account>) = {
                    let svc = crate::accounts::lock_service(&reconcile_service);
                    let mut seen = std::collections::HashSet::new();
                    let accounts: Vec<Account> = affected_ids
                        .iter()
                        .filter(|id| seen.insert(id.as_str()))
                        .filter_map(|id| svc.get(id).ok())
                        .collect();
                    let offline_only_accounts: Vec<Account> = offline_window_only_ids
                        .iter()
                        .filter(|id| seen.insert(id.as_str()))
                        .filter_map(|id| svc.get(id).ok())
                        .collect();
                    (accounts, offline_only_accounts)
                };
                for account in &accounts {
                    let _ = reconcile_bodies
                        .set_account_offline_window(&account.id, account.offline_window);
                    Self::start_workers(
                        &reconcile_sync,
                        &reconcile_pop3,
                        &reconcile_outbox,
                        account,
                    );
                    reconcile_bodies.notify_offline(&account.id);
                }
                for account in &offline_only_accounts {
                    let _ = reconcile_bodies
                        .set_account_offline_window(&account.id, account.offline_window);
                }
            }),
            Arc::new(move || {
                let Some(snap) = reconcile_settings_store
                    .read()
                    .ok()
                    .and_then(|store| store.get().ok())
                else {
                    return;
                };
                let mail = snap.settings.mail;
                reconcile_mark_read.store(
                    mail.mark_read_on_archive_or_delete,
                    std::sync::atomic::Ordering::Relaxed,
                );
                reconcile_unread_main.store(
                    mail.unread_counts_main_list_only,
                    std::sync::atomic::Ordering::Relaxed,
                );
                if let Ok(mut guard) = reconcile_archive_policy.write() {
                    *guard = crate::settings::ArchivePolicy::from_mail_settings(&mail);
                }
                if let Some(sync) = reconcile_settings_sync.upgrade() {
                    sync.set_global_sync_window(mail.sync_window);
                    sync.set_global_sync_interval(mail.sync_interval);
                }
                if let Some(pop3) = reconcile_settings_pop3.upgrade() {
                    pop3.set_global_sync_interval(mail.sync_interval);
                }
                if let Some(bodies) = reconcile_settings_bodies.upgrade() {
                    let _ = bodies.set_offline_window(mail.offline_window, snap.revision);
                }
            }),
        );
        // Auto-save newly sent UI recipients once the undo-send window closes
        // (`attempts == 1`), before delivery deletes the draft row.
        {
            let weak_service = Arc::downgrade(&service);
            let weak_sync = Arc::downgrade(&e2ee_sync);
            let commit_settings = shared_settings.clone();
            outbox.on_committed(move |draft_id| {
                let enabled = commit_settings
                    .read()
                    .ok()
                    .and_then(|s| s.get().ok())
                    .is_some_and(|snap| snap.settings.compose.auto_save_contacts);
                if !enabled {
                    return;
                }
                let Some(svc_arc) = weak_service.upgrade() else {
                    return;
                };
                let created_ids = {
                    let mut svc = crate::accounts::lock_service(&svc_arc);
                    match svc.auto_save_sent_draft_recipients(draft_id) {
                        Ok(ids) => ids,
                        Err(err) => {
                            if let Some(sink) = svc.diagnostics.get() {
                                sink(
                                    crate::diagnostics::DiagnosticEvent::AutoSaveContactsFailure {
                                        code: err.code,
                                    },
                                );
                            }
                            return;
                        }
                    }
                };
                if let Some(sync_mgr) = weak_sync.upgrade() {
                    for cid in created_ids {
                        sync_mgr.notify_local_dirty(
                            crate::e2ee_sync::model::record_kinds::CONTACT,
                            &cid,
                            false,
                        );
                    }
                }
            });
        }
        Ok(Self {
            _closing: Arc::new(Closing {
                service: Arc::downgrade(&service),
                readers: Arc::downgrade(&readers),
                background_maintenance,
                retired_blob_pruner,
                sync: sync.clone(),
                pop3: pop3.clone(),
                outbox: outbox.clone(),
                bodies: bodies.clone(),
                previews: previews.clone(),
                snooze: snooze.clone(),
                e2ee_sync: e2ee_sync.clone(),
                checkpoint_on_drop: std::sync::atomic::AtomicBool::new(false),
                runtime: runtime.clone(),
            }),
            service,
            readers,
            sync,
            pop3,
            outbox,
            bodies,
            previews,
            avatars: Arc::default(),
            images,
            events,
            verification: Arc::default(),
            draft_verification: Arc::default(),
            ews_discovery: Arc::default(),
            archive_undo: Arc::default(),
            snooze_undo: Arc::default(),
            set_aside_undo: Arc::default(),
            watch_reply_undo: Arc::default(),
            snooze,
            oauth_sessions: Arc::default(),
            translation,
            settings: shared_settings,
            e2ee_sync,
            notification_codes: Arc::default(),
            folder_transfers: Arc::default(),
            mark_read_on_archive_or_delete,
            unread_counts_main_list_only,
            archive_policy,
            rethread_notify,
        })
    }

    /// Binds the host's canonical `SettingsStore` so E2EE sync shares its
    /// in-memory snapshot and monotonic revision counter.
    pub fn attach_settings_store(&self, store: Arc<SettingsStore>) {
        let initial = store
            .get()
            .ok()
            .map(|snap| (snap.settings.network, snap.settings.mail));
        if let Ok(mut guard) = self.settings.write() {
            *guard = store;
        }
        if let Some((network, mail)) = initial {
            let _ = self.apply_network_settings(network);
            let _ = self.set_subject_change_threading(mail.subject_change_threading);
            self.set_mark_read_on_archive_or_delete(mail.mark_read_on_archive_or_delete);
            self.set_unread_counts_main_list_only(mail.unread_counts_main_list_only);
            self.set_archive_policy(mail.archive_mode, mail.account_archive_modes);
        }
    }

    pub(crate) fn resolve_default_net_route(
        &self,
        for_images: bool,
    ) -> Result<crate::net::NetRoute, AppError> {
        self.read_accounts()?
            .resolve_default_net_route_app(for_images)
    }

    /// Updates the global default route and immediately restarts workers for
    /// all accounts inheriting the application default route.
    pub fn apply_network_settings(&self, network: NetworkSettings) -> Result<bool, AppError> {
        crate::net::system_proxy::invalidate_cache();
        let changed = {
            let service = self.accounts()?;
            service.set_default_route(network.route)
        };
        if !changed {
            return Ok(false);
        }
        self.restart_inheriting_accounts()?;
        Ok(true)
    }

    fn restart_inheriting_accounts(&self) -> Result<(), AppError> {
        let inheriting: Vec<Account> = {
            let mut service = self.accounts()?;
            let accounts: Vec<Account> = service
                .list()?
                .into_iter()
                .filter(|account| {
                    account.connection.backend() != crate::accounts::backend::MailBackend::Local
                        && matches!(account.route, crate::accounts::types::RouteConfig::Inherit)
                })
                .collect();
            for account in &accounts {
                let _ = self.bodies.restart(&account.id, &mut service);
                self.previews.restart(&account.id);
            }
            accounts
        };
        for account in &inheriting {
            Self::start_workers(&self.sync, &self.pop3, &self.outbox, account);
            self.bodies.notify_offline(&account.id);
            self.outbox.wake(&account.id);
            self.verification.invalidate(&account.id);
        }
        Ok(())
    }

    pub fn network_proxy_password(&self) -> Result<NetworkProxyPasswordState, AppError> {
        let configured = self
            .translation
            .secrets
            .get(crate::settings::NETWORK_PROXY_PASSWORD_SECRET)?
            .is_some();
        Ok(NetworkProxyPasswordState { configured })
    }

    pub fn set_network_proxy_password(
        &self,
        password: crate::secrets::SecretValue,
    ) -> Result<NetworkProxyPasswordState, AppError> {
        let text = password.expose_secret();
        if text.is_empty()
            || text.len() > crate::accounts::MAX_SECRET_BYTES
            || text.chars().any(char::is_control)
        {
            return Err(AppError::validation("network.route.password"));
        }
        self.translation
            .secrets
            .set(crate::settings::NETWORK_PROXY_PASSWORD_SECRET, &password)?;
        crate::net::system_proxy::invalidate_cache();
        self.accounts()?.bump_default_route_revision();
        self.restart_inheriting_accounts()?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SECRET_NETWORK,
            "default",
            false,
        );
        self.network_proxy_password()
    }

    pub fn remove_network_proxy_password(&self) -> Result<NetworkProxyPasswordState, AppError> {
        self.translation
            .secrets
            .delete(crate::settings::NETWORK_PROXY_PASSWORD_SECRET)?;
        crate::net::system_proxy::invalidate_cache();
        self.accounts()?.bump_default_route_revision();
        self.restart_inheriting_accounts()?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SECRET_NETWORK,
            "default",
            true,
        );
        self.network_proxy_password()
    }

    /// Tests connectivity along either the OS static proxy / direct route (`System`)
    /// or an explicit SOCKS5 / HTTP CONNECT proxy configuration (`Proxy`).
    pub async fn test_network_route(
        &self,
        request: crate::net::probe::NetworkRouteTestInput,
    ) -> Result<crate::net::probe::NetworkRouteTestResult, AppError> {
        use crate::net::probe::{
            NetworkProxySecretScope, NetworkProxyTestPassword, NetworkRouteTestInput,
        };

        match request {
            NetworkRouteTestInput::System => Ok(crate::net::probe::probe_system_route().await),
            NetworkRouteTestInput::Proxy {
                proxy_kind,
                host,
                port,
                username,
                password,
            } => {
                let host = host.trim().to_owned();
                let username = username.trim().to_owned();
                crate::settings::DefaultNetworkRoute::Custom {
                    proxy_kind,
                    host: host.clone(),
                    port,
                    username: username.clone(),
                    image_proxy_dns: false,
                }
                .validate("network.route")?;

                let auth = if username.is_empty() {
                    None
                } else {
                    let resolved_password = match password {
                        NetworkProxyTestPassword::None => {
                            crate::secrets::SecretValue::new(String::new())
                        }
                        NetworkProxyTestPassword::Inline { value } => {
                            let text = value.expose_secret();
                            if text.len() > crate::accounts::MAX_SECRET_BYTES
                                || text.chars().any(char::is_control)
                            {
                                return Err(AppError::validation("network.route.password"));
                            }
                            value
                        }
                        NetworkProxyTestPassword::Stored { scope } => {
                            let key = match scope {
                                NetworkProxySecretScope::Network => {
                                    crate::settings::NETWORK_PROXY_PASSWORD_SECRET
                                }
                                NetworkProxySecretScope::Translation => {
                                    crate::app::translation::PROXY_PASSWORD_SECRET
                                }
                                NetworkProxySecretScope::Ai => {
                                    crate::app::ai::PROXY_PASSWORD_SECRET
                                }
                                NetworkProxySecretScope::E2eeSync => {
                                    crate::e2ee_sync::SYNC_ROUTE_PROXY_PASSWORD_SECRET
                                }
                            };
                            let settings = self
                                .settings
                                .read()
                                .map_err(|_| AppError::new(ErrorCode::Internal))?
                                .clone();
                            let e2ee_sync = self.e2ee_sync.clone();
                            let secrets = self.translation.secrets.clone();
                            let check_host = host.clone();
                            let check_user = username.clone();
                            tokio::task::spawn_blocking(
                                move || -> Result<Option<crate::secrets::SecretValue>, AppError> {
                                    let saved = match scope {
                                        NetworkProxySecretScope::Network => {
                                            match settings.get()?.settings.network.route {
                                                crate::settings::DefaultNetworkRoute::Custom {
                                                    proxy_kind,
                                                    host,
                                                    port,
                                                    username,
                                                    ..
                                                } => Some((proxy_kind, host, port, username)),
                                                _ => None,
                                            }
                                        }
                                        NetworkProxySecretScope::Translation => {
                                            match settings.get()?.settings.translation.route {
                                                crate::settings::ServiceRoute::Proxy {
                                                    proxy_kind,
                                                    host,
                                                    port,
                                                    username,
                                                } => Some((proxy_kind, host, port, username)),
                                                _ => None,
                                            }
                                        }
                                        NetworkProxySecretScope::Ai => {
                                            match settings.get()?.settings.ai.route {
                                                crate::settings::ServiceRoute::Proxy {
                                                    proxy_kind,
                                                    host,
                                                    port,
                                                    username,
                                                } => Some((proxy_kind, host, port, username)),
                                                _ => None,
                                            }
                                        }
                                        NetworkProxySecretScope::E2eeSync => {
                                            match e2ee_sync.status()?.route {
                                                crate::settings::ServiceRoute::Proxy {
                                                    proxy_kind,
                                                    host,
                                                    port,
                                                    username,
                                                } => Some((proxy_kind, host, port, username)),
                                                _ => None,
                                            }
                                        }
                                    };
                                    // Never transmit a stored proxy password to a different proxy
                                    // endpoint or username than the one saved for that scope.
                                    let scope_matches = saved.is_some_and(
                                        |(saved_kind, saved_host, saved_port, saved_user)| {
                                            saved_kind == proxy_kind
                                                && saved_host
                                                    .trim()
                                                    .trim_matches(['[', ']'])
                                                    .eq_ignore_ascii_case(
                                                        check_host.trim_matches(['[', ']']),
                                                    )
                                                && saved_port == port
                                                && saved_user.trim() == check_user
                                        },
                                    );
                                    if !scope_matches {
                                        return Ok(None);
                                    }
                                    Ok(secrets.get(key)?)
                                },
                            )
                            .await
                            .map_err(|_| AppError::new(ErrorCode::Internal))??
                            .unwrap_or_else(|| crate::secrets::SecretValue::new(String::new()))
                        }
                    };
                    Some((username, resolved_password))
                };

                let proxy = crate::net::ProxyRoute {
                    kind: proxy_kind,
                    host,
                    port,
                    auth,
                };
                Ok(crate::net::probe::probe_route(Some(proxy), false, None).await)
            }
        }
    }

    /// Accessor for the E2EE sync & backup manager.
    pub fn e2ee_sync(&self) -> Arc<crate::e2ee_sync::CloudSyncManager> {
        self.e2ee_sync.clone()
    }

    /// Marks one Layer 1 record dirty and triggers the debounced sync scheduler.
    pub fn notify_e2ee_dirty(&self, kind: &str, record_id: &str, deleted: bool) {
        self.e2ee_sync.notify_local_dirty(kind, record_id, deleted);
    }

    /// Marks the preference groups touched by a `SettingsPatch` dirty.
    pub fn notify_settings_patch_dirty(&self, patch: &crate::SettingsPatch) {
        self.notify_settings_patch_dirty_with_previous(patch, None);
    }

    /// Marks the preference groups touched by a `SettingsPatch` dirty, using
    /// `previous_mail` when available to separate `PREF_OFFLINE` (`offline_window`)
    /// from general `PREF_MAIL` edits.
    pub fn notify_settings_patch_dirty_with_previous_mail(
        &self,
        patch: &crate::SettingsPatch,
        previous_mail: Option<&crate::settings::MailSettings>,
    ) {
        let prev_app = previous_mail.map(|mail| crate::AppSettings {
            mail: mail.clone(),
            ..crate::AppSettings::default()
        });
        if prev_app.is_some()
            && patch.general.is_none()
            && patch.layout.is_none()
            && patch.notifications.is_none()
            && patch.badge.is_none()
        {
            self.notify_settings_patch_dirty_with_previous(patch, prev_app.as_ref());
        } else {
            self.notify_settings_patch_dirty_with_previous(patch, None);
        }
    }

    /// Marks only the synced preference groups whose cross-device portable
    /// projection actually changed relative to `previous`, so device-local
    /// edits (sidebar section collapse, OS notification toggles, `badge.enabled`,
    /// `general.auto_update` / `update_source` / `close_behavior`, or
    /// `mail.offline_window`) do not advance unrelated singleton HLCs or wake
    /// auto-sync unnecessarily.
    pub fn notify_settings_patch_dirty_with_previous(
        &self,
        patch: &crate::SettingsPatch,
        previous: Option<&crate::AppSettings>,
    ) {
        use crate::e2ee_sync::model::record_kinds;
        if let Some(next_general) = patch.general.as_ref() {
            let synced_general_changed = match previous {
                Some(prev) => {
                    prev.general.language != next_general.language
                        || prev.general.startup_view != next_general.startup_view
                        || prev.general.single_key_shortcuts != next_general.single_key_shortcuts
                        || prev.general.ask_download_location != next_general.ask_download_location
                }
                None => true,
            };
            if synced_general_changed {
                self.notify_e2ee_dirty(record_kinds::PREF_GENERAL, "singleton", false);
            }
        }
        if patch.appearance.is_some() {
            self.notify_e2ee_dirty(record_kinds::PREF_APPEARANCE, "singleton", false);
        }
        if let Some(next_mail) = patch.mail.as_ref() {
            match previous.map(|p| &p.mail) {
                Some(prev) => {
                    let offline_changed = prev.offline_window != next_mail.offline_window;
                    let mut prev_without_offline = prev.clone();
                    prev_without_offline.offline_window = crate::settings::OfflineWindow::Off;
                    let mut next_without_offline = next_mail.clone();
                    next_without_offline.offline_window = crate::settings::OfflineWindow::Off;
                    if prev_without_offline != next_without_offline {
                        self.notify_e2ee_dirty(record_kinds::PREF_MAIL, "singleton", false);
                    }
                    if offline_changed {
                        self.notify_e2ee_dirty(record_kinds::PREF_OFFLINE, "singleton", false);
                    }
                }
                None => {
                    self.notify_e2ee_dirty(record_kinds::PREF_MAIL, "singleton", false);
                    self.notify_e2ee_dirty(record_kinds::PREF_OFFLINE, "singleton", false);
                }
            }
        }
        if patch.security.is_some() {
            self.notify_e2ee_dirty(record_kinds::PREF_SECURITY, "singleton", false);
        }
        if patch.compose.is_some() {
            self.notify_e2ee_dirty(record_kinds::PREF_COMPOSE, "singleton", false);
        }
        if patch
            .profiles
            .as_ref()
            .is_some_and(|p| p.profiles.is_some() || p.shortcut_slots.is_some())
        {
            self.notify_profiles_dirty();
        }
        if patch.translation.is_some() {
            self.notify_e2ee_dirty(record_kinds::PREF_TRANSLATION, "singleton", false);
        }
        if patch.assistant.is_some() {
            self.notify_e2ee_dirty(record_kinds::PREF_ASSISTANT, "singleton", false);
        }
        if patch.now.is_some() {
            self.notify_e2ee_dirty(record_kinds::PREF_NOW, "singleton", false);
        }
        if patch.network.is_some() {
            self.notify_e2ee_dirty(record_kinds::PREF_NETWORK, "singleton", false);
        }
        if let Some(layout) = patch.layout.as_ref() {
            if let Some(next_order) = layout.account_order.as_ref() {
                let order_changed =
                    previous.is_none_or(|prev| &prev.layout.account_order != next_order);
                if order_changed {
                    self.notify_account_order_dirty();
                }
            }
            if layout.account_groups.is_some() || layout.account_tree_order.is_some() {
                let groups_changed = match previous {
                    Some(prev) => {
                        let next_groups = layout
                            .account_groups
                            .as_ref()
                            .unwrap_or(&prev.layout.account_groups);
                        let next_tree = layout
                            .account_tree_order
                            .as_ref()
                            .unwrap_or(&prev.layout.account_tree_order);
                        next_groups != &prev.layout.account_groups
                            || next_tree != &prev.layout.account_tree_order
                    }
                    None => true,
                };
                if groups_changed {
                    self.notify_account_groups_dirty();
                }
            }
            if let Some(next_sidebar) = layout.sidebar.as_ref() {
                let sidebar_changed = match previous {
                    Some(prev) => {
                        let mut prev_portable = prev.layout.sidebar.clone();
                        prev_portable.collapsed_sections.clear();
                        let mut next_portable = next_sidebar.clone();
                        next_portable.collapsed_sections.clear();
                        prev_portable != next_portable
                    }
                    None => true,
                };
                if sidebar_changed {
                    self.notify_e2ee_dirty(record_kinds::PREF_SIDEBAR, "singleton", false);
                }
            }
        }
        if patch.notifications.is_some() || patch.badge.is_some() {
            let alert_rules_changed = match previous {
                Some(prev) => {
                    let notif_changed = patch.notifications.as_ref().is_some_and(|next| {
                        prev.notifications.muted_accounts != next.muted_accounts
                            || prev.notifications.muted_senders != next.muted_senders
                            || prev.notifications.effective_scope() != next.effective_scope()
                    });
                    let badge_changed = patch.badge.as_ref().is_some_and(|next| {
                        prev.badge.excluded_accounts != next.excluded_accounts
                            || prev.badge.include_reminders != next.include_reminders
                    });
                    notif_changed || badge_changed
                }
                None => true,
            };
            if alert_rules_changed {
                self.notify_e2ee_dirty(record_kinds::PREF_ALERT_RULES, "singleton", false);
            }
        }
    }

    /// Called after saving profile definitions or slots, including account removal.
    pub fn notify_profiles_dirty(&self) {
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::PREF_PROFILES,
            "singleton",
            false,
        );
    }

    /// Called after account removal or settings edit changes `layout.account_order`.
    pub fn notify_account_order_dirty(&self) {
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::ACCOUNT_ORDER,
            "singleton",
            false,
        );
    }

    /// Called after saving account groups or tree order, including account removal.
    pub fn notify_account_groups_dirty(&self) {
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::ACCOUNT_GROUPS,
            "singleton",
            false,
        );
    }

    /// Marks AI settings (and optionally one connection's secret) dirty.
    pub fn notify_ai_dirty(&self, connection_id: Option<&str>, removed: bool) {
        use crate::e2ee_sync::model::record_kinds;
        self.notify_e2ee_dirty(record_kinds::PREF_AI, "singleton", false);
        self.notify_e2ee_dirty(record_kinds::PREF_ASSISTANT, "singleton", false);
        if let Some(id) = connection_id {
            self.notify_e2ee_dirty(record_kinds::SECRET_AI, id, removed);
        }
    }

    /// Best-effort bounded flush of pending debounced E2EE changes before app exit.
    pub async fn flush_e2ee_sync_on_exit(&self, budget: std::time::Duration) {
        self.e2ee_sync.flush_on_exit(budget).await;
    }

    #[cfg(test)]
    pub(crate) fn service_for_tests(&self) -> Arc<Mutex<AccountService>> {
        self.service.clone()
    }

    #[cfg(test)]
    pub(crate) fn outbox_mime_for_tests(&self, id: &str) -> Vec<u8> {
        self.accounts().unwrap().outbox_mime(id).unwrap()
    }

    pub(crate) fn accounts(&self) -> Result<MutexGuard<'_, AccountService>, AppError> {
        Ok(crate::accounts::lock_service(&self.service))
    }

    pub(crate) fn read_accounts(&self) -> Result<crate::accounts::ReadServiceGuard<'_>, AppError> {
        self.readers.checkout()
    }

    #[cfg(test)]
    pub(crate) fn with_accounts_for_test<R>(&self, f: impl FnOnce(&mut AccountService) -> R) -> R {
        f(&mut self.accounts().unwrap())
    }

    pub fn accounts_list(&self) -> Result<Vec<Account>, AppError> {
        self.read_accounts()?.list()
    }

    pub(crate) fn account_identities(
        &self,
    ) -> Result<Vec<crate::accounts::types::AccountIdentity>, AppError> {
        self.read_accounts()?.identities()
    }

    pub(crate) fn account_email_address(&self, id: &str) -> Result<String, AppError> {
        self.read_accounts()?.email_address(id)
    }

    /// The address a draft is sent from: its alias, else the account's.
    pub(crate) fn draft_sender_email_address(
        &self,
        account_id: &str,
        sender_address: Option<&str>,
    ) -> Result<String, AppError> {
        match sender_address {
            Some(address) => Ok(address.to_owned()),
            None => self.account_email_address(account_id),
        }
    }

    /// Every account's sending addresses (identities.md).
    pub fn identities_list(&self) -> Result<Vec<crate::SenderIdentity>, AppError> {
        self.read_accounts()?.identities_list()
    }

    pub fn identities_suggestions(&self) -> Result<Vec<crate::IdentitySuggestion>, AppError> {
        self.read_accounts()?.identities_suggestions()
    }

    pub fn identities_dismiss_suggestion(
        &self,
        account_id: &str,
        address: &str,
    ) -> Result<Vec<crate::IdentitySuggestion>, AppError> {
        let out = self
            .accounts()?
            .identities_dismiss_suggestion(account_id, address)?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::IDENTITY_DISMISSAL,
            &format!("{account_id}:{}", address.trim().to_ascii_lowercase()),
            false,
        );
        Ok(out)
    }

    /// The one account among `account_ids` that has `address`.
    pub(crate) fn account_of_address(
        &self,
        address: &str,
        account_ids: &[String],
    ) -> Result<String, AppError> {
        self.read_accounts()?
            .account_of_address(address, Some(account_ids))
    }

    /// Sending addresses of the given accounts only.
    pub(crate) fn identities_of(
        &self,
        account_ids: &[String],
    ) -> Result<Vec<crate::SenderIdentity>, AppError> {
        self.read_accounts()?.identities_of(account_ids)
    }

    pub fn identity_save(
        &self,
        request: crate::SaveIdentityRequest,
    ) -> Result<Vec<crate::SenderIdentity>, AppError> {
        let account_id = request.account_id.clone();
        let req_id = request.id.clone();
        let req_addr = request.address.trim().to_ascii_lowercase();
        let sig_touched = request.signature.is_some();
        let sig_is_follow = matches!(
            request.signature,
            Some(crate::identities::IdentitySignature::FollowAccount)
        );
        let reply_sig_touched = request.reply_signature.is_some();
        let reply_sig_is_auto = matches!(
            request.reply_signature,
            Some(crate::identities::IdentityReplySignature::Auto)
        );
        let tmpl_touched = request.template.is_some();
        let sent_folder_touched = request.sent_folder.is_some();
        let identities = self.accounts()?.identity_save(request)?;
        self.outbox.wake(&account_id);
        let saved = identities.iter().find(|ident| {
            ident.account_id == account_id
                && (req_id
                    .as_deref()
                    .is_some_and(|id| ident.id.as_deref() == Some(id))
                    || (req_id.is_none()
                        && ident.id.is_some()
                        && ident.address.eq_ignore_ascii_case(&req_addr)))
        });
        if let Some(ident) = saved
            && let Some(real_id) = ident.id.as_deref()
        {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SENDER_IDENTITY,
                real_id,
                false,
            );
            if sig_touched {
                self.notify_e2ee_dirty(
                    crate::e2ee_sync::model::record_kinds::SIGNATURE_BINDING,
                    &format!("identity:{real_id}"),
                    sig_is_follow,
                );
            }
            if reply_sig_touched {
                self.notify_e2ee_dirty(
                    crate::e2ee_sync::model::record_kinds::SIGNATURE_REPLY_BINDING,
                    &format!("identity:{real_id}"),
                    reply_sig_is_auto,
                );
            }
            if sent_folder_touched {
                self.notify_e2ee_dirty(
                    crate::e2ee_sync::model::record_kinds::SENT_FOLDER_TARGET,
                    &format!("identity:{real_id}"),
                    ident.sent_folder.is_none(),
                );
            }
            if tmpl_touched {
                for kind in [
                    crate::DraftKind::New,
                    crate::DraftKind::Reply,
                    crate::DraftKind::ReplyAll,
                    crate::DraftKind::Forward,
                ] {
                    let kind_str = match kind {
                        crate::DraftKind::New => "new",
                        crate::DraftKind::Reply => "reply",
                        crate::DraftKind::ReplyAll => "replyAll",
                        crate::DraftKind::Forward => "forward",
                    };
                    let has_override = ident.template.iter().any(|t| {
                        t.kind == kind
                            && !matches!(t.selection, crate::AccountTemplateMode::FollowDefault)
                    });
                    self.notify_e2ee_dirty(
                        crate::e2ee_sync::model::record_kinds::TEMPLATE_BINDING,
                        &format!("identity:{real_id}:{kind_str}"),
                        !has_override,
                    );
                }
            }
        }
        Ok(identities)
    }

    pub fn identity_save_primary(
        &self,
        request: crate::SavePrimaryIdentityRequest,
    ) -> Result<Vec<crate::SenderIdentity>, AppError> {
        let account_id = request.account_id.clone();
        let sent_folder_touched = request.sent_folder.is_some();
        let sent_folder_cleared = request.sent_folder.as_ref().is_some_and(Option::is_none);
        let identities = self.accounts()?.identity_save_primary(request)?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::ACCOUNT,
            &account_id,
            false,
        );
        if sent_folder_touched {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SENT_FOLDER_TARGET,
                &format!("account:{account_id}"),
                sent_folder_cleared,
            );
        }
        Ok(identities)
    }

    pub fn identity_delete(&self, id: &str) -> Result<Vec<crate::SenderIdentity>, AppError> {
        let (account_id, identities) = {
            let mut accounts = self.accounts()?;
            let account_id = accounts
                .identities_of(&[])?
                .into_iter()
                .find(|identity| identity.id.as_deref() == Some(id))
                .map(|identity| identity.account_id);
            let identities = accounts.identity_delete(id)?;
            (account_id, identities)
        };
        self.verification.invalidate_identity(id);
        if let Some(account_id) = account_id {
            self.outbox.wake(&account_id);
        }
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SENDER_IDENTITY,
            id,
            true,
        );
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SECRET_IDENTITY_SMTP,
            id,
            true,
        );
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SENT_FOLDER_TARGET,
            &format!("identity:{id}"),
            true,
        );
        Ok(identities)
    }

    pub fn identity_save_smtp(
        &self,
        request: crate::SaveIdentitySmtpRequest,
    ) -> Result<Vec<crate::SenderIdentity>, AppError> {
        let account_id = request.account_id.clone();
        let identity_id = request.identity_id.clone();
        let identities = self.accounts()?.identity_save_smtp(request)?;
        self.verification.invalidate_identity(&identity_id);
        self.outbox.wake(&account_id);
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SENDER_IDENTITY,
            &identity_id,
            false,
        );
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SECRET_IDENTITY_SMTP,
            &identity_id,
            false,
        );
        Ok(identities)
    }

    pub fn identity_remove_smtp(
        &self,
        target: crate::IdentitySmtpTarget,
    ) -> Result<Vec<crate::SenderIdentity>, AppError> {
        let account_id = target.account_id.clone();
        let identity_id = target.identity_id.clone();
        let identities = self.accounts()?.identity_remove_smtp(target)?;
        self.verification.invalidate_identity(&identity_id);
        self.outbox.wake(&account_id);
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SENDER_IDENTITY,
            &identity_id,
            false,
        );
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SECRET_IDENTITY_SMTP,
            &identity_id,
            true,
        );
        Ok(identities)
    }

    pub fn identity_set_default(
        &self,
        request: crate::SetDefaultIdentityRequest,
    ) -> Result<Vec<crate::SenderIdentity>, AppError> {
        let account_id = request.account_id.clone();
        let next_id = request.identity_id.clone();
        let (prev_default_id, identities) = {
            let mut accounts = self.accounts()?;
            let prev = accounts
                .identities_of(std::slice::from_ref(&account_id))?
                .into_iter()
                .find(|ident| ident.is_default)
                .and_then(|ident| ident.id);
            let identities = accounts.identity_set_default(request)?;
            (prev, identities)
        };
        if let Some(prev_id) = prev_default_id.as_deref()
            && Some(prev_id) != next_id.as_deref()
        {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SENDER_IDENTITY,
                prev_id,
                false,
            );
        }
        if let Some(id) = next_id.as_deref() {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SENDER_IDENTITY,
                id,
                false,
            );
        }
        Ok(identities)
    }

    pub fn get_account(&self, id: &str) -> Result<Account, AppError> {
        self.read_accounts()?.get(id)
    }

    /// Accounts the user has sent from (not undone), the most recent first.
    pub(crate) fn recent_sender_accounts(&self) -> Result<Vec<String>, AppError> {
        self.read_accounts()?.recent_sender_accounts()
    }

    /// Checks durable account metadata without consulting the host's credentials.
    pub(crate) fn require_account_exists(&self, id: &str) -> Result<(), AppError> {
        self.read_accounts()?.check_account(id)
    }

    /// Whether the account's stored connection is a POP3 one, read through the
    /// same single resolution every other backend decision uses.
    fn is_pop3(&self, account_id: &str) -> bool {
        self.read_accounts()
            .ok()
            .and_then(|service| service.account_backend(account_id).ok())
            .is_some_and(|backend| backend == crate::accounts::backend::MailBackend::Pop3)
    }

    /// Starts the background workers one account's backend uses.
    ///
    /// A POP3 account gets its serial worker and never reaches `SyncManager`,
    /// so no IMAP round, IDLE watcher or body download is ever started for it.
    /// Only an account that can send gets an outbox worker; a receive-only
    /// POP3 account has no SMTP endpoint to send through.
    fn start_workers(
        sync: &SyncManager,
        pop3: &crate::sync::pop3::Pop3Manager,
        outbox: &OutboxManager,
        account: &Account,
    ) {
        if account.connection.backend() == crate::accounts::backend::MailBackend::Pop3 {
            // A connection change may have moved this account off IMAP/EWS.
            sync.stop(&account.id);
            pop3.restart(&account.id);
        } else {
            pop3.stop(&account.id);
            sync.restart(&account.id);
        }
        if account.can_send() {
            outbox.start(&account.id);
        } else {
            outbox.stop(&account.id);
        }
    }

    /// Stops every worker an account may have started, whichever backend it
    /// used before the change.
    fn retire_workers(&self, account_id: &str) {
        self.sync.retire(account_id);
        self.pop3.retire(account_id);
        self.outbox.retire(account_id);
    }

    /// Creates an account and starts syncing it.
    pub fn create_account(&self, request: CreateAccountRequest) -> Result<Account, AppError> {
        let account = self.accounts()?.create(request)?;
        if account.offline_window.is_some() {
            let _ = self
                .bodies
                .set_account_offline_window(&account.id, account.offline_window);
        }
        Self::start_workers(&self.sync, &self.pop3, &self.outbox, &account);
        self.bodies.notify_offline(&account.id);
        if account.connection.backend() != crate::accounts::backend::MailBackend::Local {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::ACCOUNT,
                &account.id,
                false,
            );
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SECRET_ACCOUNT,
                &account.id,
                false,
            );
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::ACCOUNT_OFFLINE,
                &account.id,
                false,
            );
        }
        Ok(account)
    }

    /// Removes only local account data. The sending check and deletion share
    /// the service lock, so a queue worker cannot claim a message between them.
    pub fn remove_account(
        &self,
        request: RemoveAccountRequest,
    ) -> Result<AccountRemoval, AppError> {
        let removed = {
            let mut service = self.accounts()?;
            let removed = service.remove(request)?;
            // All body work takes these locks in service -> flights order.
            // The deletion has committed: retiring work must not report a
            // cleanup failure as though the account were still present.
            self.bodies.retire(&removed.account_id);
            self.previews.retire(&removed.account_id);
            self.notification_codes.retire(&removed.account_id);
            removed
        };
        self.retire_workers(&removed.account_id);
        self.verification.invalidate(&removed.account_id);
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::ACCOUNT,
            &removed.account_id,
            true,
        );
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SECRET_ACCOUNT,
            &removed.account_id,
            true,
        );
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::ACCOUNT_OFFLINE,
            &removed.account_id,
            true,
        );
        self.events
            .emit(&CoreEvent::AccountRemoved(removed.clone()));
        // Saved assistant conversations that dealt with the account went with
        // it (in the same transaction); history lists refetch.
        self.events.emit(&CoreEvent::AssistantConversationsChanged(
            crate::assistant::ConversationsChanged {
                conversation_id: None,
                change: crate::assistant::ConversationChange::Cleared,
            },
        ));
        for draft_id in &removed.draft_ids {
            self.events.emit(&CoreEvent::DraftChanged(DraftChanged {
                draft_id: draft_id.clone(),
                account_id: removed.account_id.clone(),
                change: DraftChange::Deleted,
            }));
        }
        Ok(removed)
    }

    /// Replaces an account's connection and restarts its sync right away, so
    /// no connection made under the old server, route or credentials survives.
    pub fn update_account_connection(
        &self,
        request: UpdateConnectionRequest,
    ) -> Result<Account, AppError> {
        let (account, body_restart) = {
            let mut service = self.accounts()?;
            let account = service.update_connection(request)?;
            let body_restart = self.bodies.restart(&account.id, &mut service);
            self.previews.restart(&account.id);
            (account, body_restart)
        };
        // The configuration is committed even if resetting a body state fails.
        // Always retire the old header connection before returning that error.
        Self::start_workers(&self.sync, &self.pop3, &self.outbox, &account);
        self.bodies.notify_offline(&account.id);
        // Queued mail follows the new route and credentials on its next
        // attempt; a changed address fails the unsent items.
        self.outbox.wake(&account.id);
        self.verification.invalidate(&account.id);
        if account.connection.backend() != crate::accounts::backend::MailBackend::Local {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::ACCOUNT,
                &account.id,
                false,
            );
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SECRET_ACCOUNT,
                &account.id,
                false,
            );
        }
        body_restart?;
        Ok(account)
    }

    /// Replaces only an account's network route and immediately restarts its
    /// background workers. Works for all non-local backends including OAuth2.
    pub fn update_account_route(
        &self,
        request: UpdateAccountRouteRequest,
    ) -> Result<Account, AppError> {
        let (account, body_restart) = {
            let mut service = self.accounts()?;
            let account = service.update_route(request)?;
            let body_restart = self.bodies.restart(&account.id, &mut service);
            self.previews.restart(&account.id);
            (account, body_restart)
        };
        Self::start_workers(&self.sync, &self.pop3, &self.outbox, &account);
        self.bodies.notify_offline(&account.id);
        self.outbox.wake(&account.id);
        self.verification.invalidate(&account.id);
        if account.connection.backend() != crate::accounts::backend::MailBackend::Local {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::ACCOUNT,
                &account.id,
                false,
            );
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SECRET_ACCOUNT,
                &account.id,
                false,
            );
        }
        body_restart?;
        Ok(account)
    }

    /// Updates an account's profile. Sync and body downloads keep running, and
    /// an expanded per-account sync window schedules historical backfill.
    pub fn update_account_profile(
        &self,
        request: UpdateProfileRequest,
    ) -> Result<Account, AppError> {
        let (account, queued, interval_changed, offline_window_changed) = {
            let mut service = self.accounts()?;
            let existing = service.get(&request.account_id).ok();
            let previous_interval = existing.as_ref().and_then(|acct| acct.sync_interval);
            let previous_offline_window = existing.as_ref().and_then(|acct| acct.offline_window);
            let account = service.update_profile(request)?;
            let effective = account
                .sync_window
                .unwrap_or_else(|| self.sync.global_sync_window());
            let queued = service.schedule_account_backfill(
                &account.id,
                effective,
                chrono::Utc::now().date_naive(),
            )?;
            let interval_changed = account.sync_interval != previous_interval;
            let offline_window_changed = account.offline_window != previous_offline_window;
            (account, queued, interval_changed, offline_window_changed)
        };
        if queued {
            self.sync.wake_backfill(&account.id);
        }
        self.sync.emit_backfill_tasks();
        if interval_changed {
            if account.connection.backend() == crate::accounts::backend::MailBackend::Pop3 {
                self.pop3.on_account_sync_interval_changed();
            } else {
                self.sync.on_account_sync_interval_changed(&account.id);
            }
        }
        if offline_window_changed {
            let _ = self
                .bodies
                .set_account_offline_window(&account.id, account.offline_window);
        }
        if account.connection.backend() != crate::accounts::backend::MailBackend::Local {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::ACCOUNT,
                &account.id,
                false,
            );
            if offline_window_changed {
                self.notify_e2ee_dirty(
                    crate::e2ee_sync::model::record_kinds::ACCOUNT_OFFLINE,
                    &account.id,
                    false,
                );
            }
        }
        Ok(account)
    }

    /// Sets or clears an account's custom icon (preset, emoji, or normalized upload).
    pub fn set_account_icon(
        &self,
        request: crate::accounts::types::SetAccountIconRequest,
    ) -> Result<Account, AppError> {
        let account = {
            let mut service = self.accounts()?;
            service.set_icon(request)?
        };
        if account.connection.backend() != crate::accounts::backend::MailBackend::Local {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::ACCOUNT,
                &account.id,
                false,
            );
        }
        Ok(account)
    }

    /// Returns the normalized custom uploaded icon for an account, if configured.
    pub fn get_account_icon(
        &self,
        account_id: &str,
    ) -> Result<Option<crate::accounts::types::AccountCustomIconData>, AppError> {
        let service = self.read_accounts()?;
        service.get_icon(account_id)
    }

    pub fn mail_folders(&self, account_id: &str) -> Result<Vec<Folder>, AppError> {
        self.read_accounts()?
            .mail_folders_with_options(account_id, self.unread_counts_main_list_only())
    }

    pub(crate) fn mail_folders_light(&self, account_id: &str) -> Result<Vec<Folder>, AppError> {
        self.read_accounts()?.mail_folders_light(account_id)
    }

    /// Creates a folder in the local container, which is created on demand.
    pub fn create_local_folder(
        &self,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<Folder, AppError> {
        let folder = self.accounts()?.create_local_folder(name, parent_id)?;
        // The first local folder also creates the container, after launch. Give
        // it its write-back loop now so deletions made in this session run when
        // their undo window closes instead of waiting for the next start.
        self.sync.restart(&folder.account_id);
        Ok(folder)
    }

    /// Renames a user-created local folder.
    pub fn rename_local_folder(&self, folder_id: &str, name: &str) -> Result<Folder, AppError> {
        self.accounts()?.rename_local_folder(folder_id, name)
    }

    /// Deletes a local folder after moving its mail into the container's
    /// Trash; only emptying Trash deletes it for good.
    pub fn delete_local_folder(
        &self,
        folder_id: &str,
    ) -> Result<crate::mail::LocalFolderDeletion, AppError> {
        self.accounts()?.delete_local_folder(folder_id)
    }

    pub fn list_emails(&self, query: &EmailListQuery) -> Result<EmailPage, AppError> {
        let (page, on_demand) = {
            let service = self.read_accounts()?;
            let page = service.list_emails(query)?;
            let on_demand = match (query.folder_id.as_deref(), query.cursor.as_deref()) {
                (Some(folder_id), None) => service
                    .on_demand_mirror_folder_account(folder_id)
                    .ok()
                    .flatten()
                    .map(|account_id| (account_id, folder_id.to_owned())),
                _ => None,
            };
            (page, on_demand)
        };
        if let Some((account_id, folder_id)) = on_demand {
            self.sync.request_folder(&account_id, &folder_id);
        }
        Ok(page)
    }

    /// "Select all": the first 500 emails `list_emails` would show for the
    /// query, in the same order, ignoring its `limit` and `cursor`.
    pub fn select_emails(&self, query: &EmailListQuery) -> Result<EmailSelection, AppError> {
        self.read_accounts()?.select_emails(query)
    }

    /// The senders aggregated into one list row, with their visible message counts.
    pub fn list_contact_aggregations(&self) -> Result<Vec<ContactAggregation>, AppError> {
        self.read_accounts()?.list_contact_aggregations()
    }

    /// Recipient suggestions for a composer address field, from saved contacts
    /// and mail already on this device. `limit` defaults to 8, at most 20.
    pub fn mail_contacts(
        &self,
        query: &str,
        limit: Option<u32>,
    ) -> Result<Vec<ContactSuggestion>, AppError> {
        self.read_accounts()?.mail_contacts(query, limit)
    }

    pub fn mail_contacts_with_options(
        &self,
        query: &str,
        limit: Option<u32>,
        include_groups: bool,
    ) -> Result<Vec<ContactSuggestion>, AppError> {
        self.read_accounts()?
            .mail_contacts_with_options(query, limit, include_groups)
    }

    pub fn list_contacts(&self) -> Result<Vec<crate::Contact>, AppError> {
        self.read_accounts()?.list_contacts()
    }

    pub fn get_contact(&self, id: &str) -> Result<Option<crate::Contact>, AppError> {
        self.read_accounts()?.get_contact(id)
    }

    pub fn upsert_contact(
        &self,
        input: crate::UpsertContactInput,
    ) -> Result<crate::Contact, AppError> {
        let (contact, unsuppressed) = {
            let mut accounts = self.accounts()?;
            let suppressed_before: std::collections::HashSet<String> = accounts
                .storage()
                .export_synced_contact_suppressions()?
                .into_iter()
                .map(|addr| addr.to_ascii_lowercase())
                .collect();
            let contact = accounts.upsert_contact(input)?;
            let unsuppressed: Vec<String> = contact
                .emails
                .iter()
                .filter(|email| suppressed_before.contains(&email.address.to_ascii_lowercase()))
                .map(|email| email.address.clone())
                .collect();
            (contact, unsuppressed)
        };
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::CONTACT,
            &contact.id,
            false,
        );
        for addr in unsuppressed {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::CONTACT_SUPPRESSION,
                &addr,
                true,
            );
        }
        Ok(contact)
    }

    pub fn delete_contact(&self, id: &str) -> Result<bool, AppError> {
        let id = id.trim();
        let deleted = self.accounts()?.delete_contact(id)?;
        if deleted {
            self.notify_e2ee_dirty(crate::e2ee_sync::model::record_kinds::CONTACT, id, true);
        }
        Ok(deleted)
    }

    pub fn list_contact_groups(&self) -> Result<Vec<crate::ContactGroup>, AppError> {
        self.read_accounts()?.list_contact_groups()
    }

    pub fn upsert_contact_group(
        &self,
        input: crate::UpsertContactGroupInput,
    ) -> Result<crate::ContactGroup, AppError> {
        let (group, affected_contacts) = self.accounts()?.upsert_contact_group(input)?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::CONTACT_GROUP,
            &group.id,
            false,
        );
        for cid in affected_contacts {
            self.notify_e2ee_dirty(crate::e2ee_sync::model::record_kinds::CONTACT, &cid, false);
        }
        Ok(group)
    }

    pub fn delete_contact_group(&self, id: &str) -> Result<bool, AppError> {
        let id = id.trim();
        let (deleted, affected_contacts) = self.accounts()?.delete_contact_group(id)?;
        if deleted {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::CONTACT_GROUP,
                id,
                true,
            );
            for cid in affected_contacts {
                self.notify_e2ee_dirty(crate::e2ee_sync::model::record_kinds::CONTACT, &cid, false);
            }
        }
        Ok(deleted)
    }

    pub fn list_collected_contacts(
        &self,
        query: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Vec<crate::CollectedContact>, AppError> {
        self.read_accounts()?.list_collected_contacts(query, limit)
    }

    pub fn list_collected_contacts_with_options(
        &self,
        query: Option<&str>,
        limit: Option<u32>,
        include_saved: bool,
        sort: crate::CollectedContactSort,
    ) -> Result<Vec<crate::CollectedContact>, AppError> {
        self.read_accounts()?.list_collected_contacts_with_options(
            query,
            limit,
            include_saved,
            sort,
        )
    }

    pub fn list_suppressed_suggestions(&self) -> Result<Vec<String>, AppError> {
        self.read_accounts()?.list_suppressed_suggestions()
    }

    pub fn set_suggestion_suppression(
        &self,
        address: &str,
        suppressed: bool,
    ) -> Result<(), AppError> {
        self.accounts()?
            .set_suggestion_suppression(address, suppressed)?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::CONTACT_SUPPRESSION,
            address.trim(),
            !suppressed,
        );
        Ok(())
    }

    pub fn import_contacts_vcard(
        &self,
        vcard_text: &str,
    ) -> Result<crate::VcardImportResult, AppError> {
        let (result, touched_contacts, created_groups, unsuppressed) = {
            let mut accounts = self.accounts()?;
            let before = accounts.storage().export_synced_contact_suppressions()?;
            let (result, touched_contacts, created_groups) =
                accounts.import_contacts_vcard(vcard_text)?;
            let after: std::collections::HashSet<String> = accounts
                .storage()
                .export_synced_contact_suppressions()?
                .into_iter()
                .map(|a| a.to_ascii_lowercase())
                .collect();
            let unsuppressed: Vec<String> = before
                .into_iter()
                .filter(|addr| !after.contains(&addr.to_ascii_lowercase()))
                .collect();
            (result, touched_contacts, created_groups, unsuppressed)
        };
        for gid in created_groups {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::CONTACT_GROUP,
                &gid,
                false,
            );
        }
        for cid in touched_contacts {
            self.notify_e2ee_dirty(crate::e2ee_sync::model::record_kinds::CONTACT, &cid, false);
        }
        for addr in unsuppressed {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::CONTACT_SUPPRESSION,
                &addr,
                true,
            );
        }
        Ok(result)
    }

    pub fn export_contacts_vcard(
        &self,
        contact_ids: Option<&[String]>,
    ) -> Result<crate::VcardExportResult, AppError> {
        self.read_accounts()?.export_contacts_vcard(contact_ids)
    }

    pub fn merge_contacts(
        &self,
        input: crate::MergeContactsInput,
    ) -> Result<crate::Contact, AppError> {
        let (merged, deleted_sources, unsuppressed) = {
            let mut accounts = self.accounts()?;
            let before = accounts.storage().export_synced_contact_suppressions()?;
            let (merged, deleted_sources) = accounts.merge_contacts(input)?;
            let after: std::collections::HashSet<String> = accounts
                .storage()
                .export_synced_contact_suppressions()?
                .into_iter()
                .map(|a| a.to_ascii_lowercase())
                .collect();
            let unsuppressed: Vec<String> = before
                .into_iter()
                .filter(|addr| !after.contains(&addr.to_ascii_lowercase()))
                .collect();
            (merged, deleted_sources, unsuppressed)
        };
        if merged.book_id == crate::LOCAL_DEFAULT_BOOK_ID {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::CONTACT,
                &merged.id,
                false,
            );
            for src_id in deleted_sources {
                self.notify_e2ee_dirty(
                    crate::e2ee_sync::model::record_kinds::CONTACT,
                    &src_id,
                    true,
                );
            }
        }
        for addr in unsuppressed {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::CONTACT_SUPPRESSION,
                &addr,
                true,
            );
        }
        Ok(merged)
    }

    pub fn import_contacts_csv(&self, csv_text: &str) -> Result<crate::CsvImportResult, AppError> {
        let (result, touched_contacts, created_groups, unsuppressed) = {
            let mut accounts = self.accounts()?;
            let before = accounts.storage().export_synced_contact_suppressions()?;
            let (result, touched_contacts, created_groups) =
                accounts.import_contacts_csv(csv_text)?;
            let after: std::collections::HashSet<String> = accounts
                .storage()
                .export_synced_contact_suppressions()?
                .into_iter()
                .map(|a| a.to_ascii_lowercase())
                .collect();
            let unsuppressed: Vec<String> = before
                .into_iter()
                .filter(|addr| !after.contains(&addr.to_ascii_lowercase()))
                .collect();
            (result, touched_contacts, created_groups, unsuppressed)
        };
        for gid in created_groups {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::CONTACT_GROUP,
                &gid,
                false,
            );
        }
        for cid in touched_contacts {
            self.notify_e2ee_dirty(crate::e2ee_sync::model::record_kinds::CONTACT, &cid, false);
        }
        for addr in unsuppressed {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::CONTACT_SUPPRESSION,
                &addr,
                true,
            );
        }
        Ok(result)
    }

    pub fn export_contacts_csv(
        &self,
        contact_ids: Option<&[String]>,
    ) -> Result<crate::CsvExportResult, AppError> {
        self.read_accounts()?.export_contacts_csv(contact_ids)
    }

    pub fn list_contact_interaction_stats(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<crate::ContactInteractionStats>, AppError> {
        self.read_accounts()?
            .list_contact_interaction_stats(account_ids)
    }

    pub fn list_correspondent_attachments(
        &self,
        addresses: &[String],
        account_ids: Option<&[String]>,
        limit: Option<u32>,
    ) -> Result<crate::CorrespondentAttachmentsPage, AppError> {
        self.read_accounts()?
            .list_correspondent_attachments(addresses, account_ids, limit)
    }

    pub fn list_organization_peers(
        &self,
        addresses: &[String],
        company: Option<&str>,
        account_ids: Option<&[String]>,
        exclude_contact_id: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Vec<crate::OrganizationPeer>, AppError> {
        self.read_accounts()?.list_organization_peers(
            addresses,
            company,
            account_ids,
            exclude_contact_id,
            limit,
        )
    }

    pub fn email_context_snapshot(
        &self,
        email_id: &str,
        account_ids: Option<&[String]>,
        focus_address: Option<&str>,
    ) -> Result<crate::EmailContextSnapshot, AppError> {
        self.read_accounts()?
            .email_context_snapshot(email_id, account_ids, focus_address)
    }

    pub fn extract_contact_signature_offline(
        &self,
        addresses: &[String],
    ) -> Result<crate::ExtractedContactProfile, AppError> {
        self.read_accounts()?
            .extract_contact_signature_offline(addresses)
    }

    /// Starts or stops aggregating an email address or `(address + senderName)`
    /// pair across all accounts, returning the replaced/removed rules for undo.
    pub fn set_contact_aggregation(
        &self,
        address: &str,
        sender_name: Option<&str>,
        aggregated: bool,
        custom_name: Option<&str>,
    ) -> Result<Vec<SavedContactAggregation>, AppError> {
        self.set_contact_aggregation_with_mode(address, sender_name, aggregated, custom_name, None)
    }

    /// Sets a rule and optionally updates its subject grouping mode.
    pub fn set_contact_aggregation_with_mode(
        &self,
        address: &str,
        sender_name: Option<&str>,
        aggregated: bool,
        custom_name: Option<&str>,
        group_by_subject: Option<bool>,
    ) -> Result<Vec<SavedContactAggregation>, AppError> {
        self.set_contact_aggregation_with_options(
            address,
            sender_name,
            aggregated,
            custom_name,
            group_by_subject,
            false,
        )
    }

    /// Sets, exempts, or removes a contact aggregation rule.
    pub fn set_contact_aggregation_with_options(
        &self,
        address: &str,
        sender_name: Option<&str>,
        aggregated: bool,
        custom_name: Option<&str>,
        group_by_subject: Option<bool>,
        exempt: bool,
    ) -> Result<Vec<SavedContactAggregation>, AppError> {
        let normalized_addr = address.trim().to_ascii_lowercase();
        let (previous, before_keys, after_keys) = {
            let mut accounts = self.accounts()?;
            let before_keys: std::collections::HashSet<String> = accounts
                .storage()
                .export_synced_contact_aggregations()?
                .into_iter()
                .filter(|r| r.address == normalized_addr)
                .map(|r| r.sender_name_key)
                .collect();
            let previous = accounts.set_contact_aggregation_scoped_with_options(
                address,
                sender_name,
                aggregated,
                custom_name,
                group_by_subject,
                exempt,
            )?;
            let after_keys: std::collections::HashSet<String> = accounts
                .storage()
                .export_synced_contact_aggregations()?
                .into_iter()
                .filter(|r| r.address == normalized_addr)
                .map(|r| r.sender_name_key)
                .collect();
            (previous, before_keys, after_keys)
        };
        for key in before_keys.difference(&after_keys) {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::CONTACT_AGGREGATION,
                &format!("{normalized_addr}\n{key}"),
                true,
            );
        }
        for key in &after_keys {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::CONTACT_AGGREGATION,
                &format!("{normalized_addr}\n{key}"),
                false,
            );
        }
        Ok(previous)
    }

    /// Updates or clears the local custom display name on an existing aggregation rule.
    pub fn rename_contact_aggregation(
        &self,
        address: &str,
        sender_name: Option<&str>,
        custom_name: Option<&str>,
    ) -> Result<ContactAggregation, AppError> {
        let updated =
            self.accounts()?
                .rename_contact_aggregation(address, sender_name, custom_name)?;
        let normalized_addr = updated.address.trim().to_ascii_lowercase();
        let sn_key = updated
            .sender_name
            .as_deref()
            .map(|name| {
                name.trim_matches([' ', '\t', '\n', '\r'])
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::CONTACT_AGGREGATION,
            &format!("{normalized_addr}\n{sn_key}"),
            false,
        );
        Ok(updated)
    }

    /// Inspects distinct sender names and existing aggregation rules on `address`.
    pub fn inspect_contact_aggregation(
        &self,
        address: &str,
        sender_name: Option<&str>,
    ) -> Result<ContactSenderPreview, AppError> {
        self.read_accounts()?
            .inspect_contact_aggregation(address, sender_name)
    }

    /// Configured global priority and local block sender rules, together with
    /// the user's own addresses that cannot be blocked.
    pub fn list_sender_rules(&self) -> Result<SenderRulesSnapshot, AppError> {
        self.read_accounts()?.list_sender_rules()
    }

    /// Sets or clears global priority / local block flags for an exact sender
    /// address, returning the prior state. Emits `MailStateChanged` when changed
    /// so lists, badge counts, conversations, and overviews refresh.
    pub fn set_sender_rule(
        &self,
        address: &str,
        state: SenderRuleState,
    ) -> Result<SenderRuleState, AppError> {
        self.set_sender_rule_with_options(address, state, false)
    }

    pub fn set_sender_rule_with_options(
        &self,
        address: &str,
        state: SenderRuleState,
        clear_message_overrides: bool,
    ) -> Result<SenderRuleState, AppError> {
        let previous = self.accounts()?.set_sender_rule_with_options(
            address,
            state.clone(),
            clear_message_overrides,
        )?;
        if previous != state || clear_message_overrides {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SENDER_RULE,
                &address.trim().to_ascii_lowercase(),
                state == SenderRuleState::default(),
            );
            self.events.emit(&CoreEvent::MailStateChanged(
                crate::events::MailStateChanged {
                    account_ids: Vec::new(),
                    email_ids: Vec::new(),
                    source: crate::events::MailChangeSource::User,
                    kind: crate::events::MailStateChangeKind::SenderRule,
                    changed_count: 1,
                    undo_token: None,
                },
            ));
        }
        Ok(previous)
    }

    /// Whether the sender of `email_id` is currently blocked by local sender rules.
    pub fn is_email_sender_blocked(&self, email_id: &str) -> Result<bool, AppError> {
        self.read_accounts()?.is_message_sender_blocked(email_id)
    }

    /// Pure read-only single-snapshot lookup of cached reader HTML, validated
    /// links, and whether `sanitizer_version` matches `SANITIZER_VERSION`.
    /// Never triggers a write/rebuild (used by `mail_read_batch`).
    pub(crate) fn body_cache_for_model_readonly(
        &self,
        email_id: &str,
    ) -> Result<Option<ModelBodyCache>, AppError> {
        let service = self.read_accounts()?;
        let identity = service.body_identity(email_id)?;
        let Some(cached) = service.body_cache(&identity)? else {
            return Ok(None);
        };
        let is_current = cached.sanitizer_version == crate::mail::render::SANITIZER_VERSION;
        let links = if is_current
            && cached
                .rendered
                .links
                .iter()
                .all(|url| crate::mail::render::is_allowed_link(url))
        {
            cached.rendered.links
        } else {
            Vec::new()
        };
        Ok(Some(ModelBodyCache {
            sanitized_html: cached.rendered.sanitized_html,
            links,
            is_current,
        }))
    }

    /// Consistent single-snapshot read of cached reader HTML, validated links,
    /// and whether `sanitizer_version` matches `SANITIZER_VERSION`, for
    /// `mail_read`. If a cached body has an older `sanitizer_version`,
    /// attempts a local-only blocking rebuild (no network) once so links and
    /// HTML stay aligned with the current sanitizer.
    pub(crate) fn body_cache_for_model(
        &self,
        email_id: &str,
    ) -> Result<Option<ModelBodyCache>, AppError> {
        let first = self.body_cache_for_model_readonly(email_id)?;
        if let Some(ModelBodyCache {
            is_current: false, ..
        }) = &first
        {
            let _ = self
                .bodies
                .refresh_blocking(email_id.to_owned(), std::time::Duration::from_secs(10));
            return self.body_cache_for_model_readonly(email_id);
        }
        Ok(first)
    }

    pub(crate) fn email_summary(&self, email_id: &str) -> Result<crate::EmailSummary, AppError> {
        self.read_accounts()?.email_summary(email_id)
    }

    pub fn get_email(&self, email_id: &str) -> Result<EmailDetail, AppError> {
        let snapshot_read = {
            let service = self.read_accounts()?;
            service.prepare_email_read_snapshot(email_id)?
        };
        let read = match snapshot_read {
            Some(read) => read,
            None => self.accounts()?.prepare_email_read(email_id)?,
        };
        Ok(read.finish())
    }

    /// Async detail read used by host RPC (`emails_get`). When a cached body
    /// with attachments or HTML carries an older `SANITIZER_VERSION` (or a
    /// local sanitizer rebuild is already in flight), rebuilds `message_bodies`
    /// and `message_parts` from the local MIME blob first so attachment
    /// metadata self-heals on first open without flashing `fetching`.
    pub async fn get_email_async(&self, email_id: String) -> Result<EmailDetail, AppError> {
        let core = self.clone();
        let id = email_id.clone();
        let (detail, needs_refresh) =
            tokio::task::spawn_blocking(move || -> Result<_, AppError> {
                let mut detail = core.get_email(&id)?;
                let mut needs_refresh = false;
                match detail.summary.body_state {
                    crate::mail::BodyState::Ready
                        if !detail.attachments.is_empty()
                            || detail.body.as_ref().is_some_and(|b| b.has_html) =>
                    {
                        let stamp_opt = {
                            let service = core.read_accounts()?;
                            match service.body_identity(&id) {
                                Ok(identity) => Some(service.body_stamp(&identity)?),
                                Err(_) => None,
                            }
                        };
                        match stamp_opt {
                            Some(Some((_, version))) => {
                                needs_refresh = version != crate::mail::render::SANITIZER_VERSION;
                            }
                            Some(None) => {
                                // Another task may have flipped `body_state` to `fetching`
                                // for a cached rebuild right after `get_email`.
                                if core.bodies.has_cached_rebuild_in_flight(&id) {
                                    needs_refresh = true;
                                } else {
                                    let latest_stamp = {
                                        let service = core.read_accounts()?;
                                        service.body_identity(&id).ok().and_then(|identity| {
                                            service.body_stamp(&identity).ok().flatten()
                                        })
                                    };
                                    if let Some((_, version)) = latest_stamp {
                                        if version != crate::mail::render::SANITIZER_VERSION {
                                            needs_refresh = true;
                                        } else if let Ok(fresh) = core.get_email(&id) {
                                            detail = fresh;
                                        }
                                    }
                                }
                            }
                            None => {}
                        }
                    }
                    crate::mail::BodyState::Fetching => {
                        if core.bodies.has_cached_rebuild_in_flight(&id) {
                            needs_refresh = true;
                        } else {
                            // A cached rebuild may have completed between `get_email` and
                            // `has_cached_rebuild_in_flight`; re-read if now `Ready`.
                            let latest_stamp = {
                                let service = core.read_accounts()?;
                                service.body_identity(&id).ok().and_then(|identity| {
                                    service.body_stamp(&identity).ok().flatten()
                                })
                            };
                            if let Some((_, version)) = latest_stamp {
                                if version != crate::mail::render::SANITIZER_VERSION {
                                    needs_refresh = true;
                                } else if let Ok(fresh) = core.get_email(&id) {
                                    detail = fresh;
                                }
                            }
                        }
                    }
                    _ => {}
                }
                Ok((detail, needs_refresh))
            })
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        if !needs_refresh {
            return Ok(detail);
        }
        let _ = self.bodies.refresh(email_id.clone()).await;
        let core = self.clone();
        match tokio::task::spawn_blocking(move || core.get_email(&email_id))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
        {
            Ok(refreshed) => Ok(refreshed),
            Err(error) if error.code == ErrorCode::NotFound => Err(error),
            Err(_) => Ok(detail),
        }
    }

    /// Pure offline RFC 5322 header & delivery-source inspection from the
    /// cached raw MIME prefix. Releases the DB read guard before touching disk
    /// and isolates parser errors via [`crate::diagnostics::addon`].
    pub fn email_header_insights(
        &self,
        email_id: &str,
    ) -> Result<crate::EmailHeaderInsights, AppError> {
        let (blobs, raw) = {
            let service = self.read_accounts()?;
            service.prepare_email_header_insights(email_id)?
        };
        let Some(raw) = raw else {
            return Ok(crate::EmailHeaderInsights::unavailable());
        };
        Ok(crate::diagnostics::addon(
            || {
                blobs
                    .read_header_prefix(&raw, crate::MAX_RAW_HEADER_BYTES + 64)
                    .map(|bytes| crate::mail::header_insights::inspect_raw_headers(&bytes))
                    .unwrap_or_else(crate::EmailHeaderInsights::unavailable)
            },
            crate::EmailHeaderInsights::unavailable,
        ))
    }

    /// The locally known messages of the email's conversation, oldest first.
    pub fn mail_conversation(&self, email_id: &str) -> Result<ConversationPage, AppError> {
        self.read_accounts()?.mail_conversation(email_id)
    }

    pub(crate) fn conversation_page(
        &self,
        email_id: &str,
        after: Option<(&str, &str)>,
        limit: u32,
    ) -> Result<ConversationPage, AppError> {
        let snapshot = {
            let service = self.read_accounts()?;
            service.conversation_page_snapshot(email_id, after, limit)?
        };
        match snapshot {
            Some(page) => Ok(page),
            None => self.accounts()?.conversation_page(email_id, after, limit),
        }
    }

    /// Local contact suggestions restricted before ranking to these accounts.
    pub fn suggest_contacts_scoped(
        &self,
        query: &str,
        limit: Option<u32>,
        account_ids: &[String],
    ) -> Result<Vec<ContactSuggestion>, AppError> {
        self.read_accounts()?
            .suggest_contacts_scoped(query, limit, Some(account_ids))
    }

    /// Explicit user-opened body request; shared work survives individual IPC
    /// waiter cancellation and always honors the account's configured route.
    pub async fn fetch_body(&self, email_id: String) -> Result<EmailDetail, AppError> {
        self.bodies.fetch(email_id).await
    }

    /// Explicit user-requested remote body reload. Preserves any existing ready
    /// local body on failure (returning the failure code transiently on the DTO).
    pub async fn refetch_body(&self, email_id: String) -> Result<EmailDetail, AppError> {
        self.bodies.refetch(email_id).await
    }

    /// Set the global background full-message offline download window across
    /// regular remote folders.
    pub fn set_offline_window(
        &self,
        window: crate::settings::OfflineWindow,
        revision: u64,
    ) -> Result<bool, AppError> {
        self.bodies.set_offline_window(window, revision)
    }

    /// Warm up to two nearby uncached bodies in each direction when a reusable
    /// same-folder IMAP session is already open.
    pub fn request_neighbor_prefetch(
        &self,
        email_id: String,
        on_cached: impl FnMut(Vec<String>) + Send + 'static,
    ) {
        self.bodies.prefetch_neighbors(email_id, on_cached);
    }

    /// Opens a body connection ahead of a likely download, when this
    /// message or one next to it still needs its body and the account has no
    /// usable connection yet. Returns at once; downloads nothing.
    pub fn warm_body_session(&self, email_id: String) {
        self.bodies.warm_session(email_id);
    }

    /// Blocking variant of [`Self::fetch_body`] for the shared tool layer,
    /// whose calls are synchronous and run on blocking threads.
    pub(crate) fn fetch_body_blocking(
        &self,
        email_id: String,
        timeout: std::time::Duration,
    ) -> Result<EmailDetail, crate::sync::bodies::BlockingFetchError> {
        self.bodies.fetch_blocking(email_id, timeout)
    }

    pub(crate) fn fetch_body_full_blocking(
        &self,
        email_id: String,
        timeout: std::time::Duration,
    ) -> Result<EmailDetail, crate::sync::bodies::BlockingFetchError> {
        self.bodies.fetch_full_blocking(email_id, timeout)
    }

    pub(crate) fn ensure_full_body_blocking(&self, email_id: &str) -> Result<(), AppError> {
        let partial = {
            let service = self.read_accounts()?;
            let identity = service.body_identity(email_id)?;
            service.body_is_partial(&identity)?
        };
        if partial {
            self.fetch_body_full_blocking(email_id.to_owned(), std::time::Duration::from_secs(120))
                .map_err(|error| match error {
                    crate::sync::bodies::BlockingFetchError::App(error) => error,
                    crate::sync::bodies::BlockingFetchError::Timeout => {
                        AppError::new(ErrorCode::BodyFetchFailed)
                    }
                    crate::sync::bodies::BlockingFetchError::Unavailable => {
                        AppError::new(ErrorCode::Internal)
                    }
                })?;
        }
        Ok(())
    }

    /// Test access to the body manager's fake connector.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn body_manager(&self) -> &Arc<BodyManager> {
        &self.bodies
    }

    /// Asks for list previews of the rows a list is showing, replacing any
    /// earlier request that has not started. Returns at once; results arrive as
    /// [`CoreEvent::Previews`]. Never competes with explicit body downloads.
    pub fn request_previews(&self, email_ids: Vec<String>) {
        self.previews.request(email_ids);
    }

    /// Marks a message read or unread, or starred or not. The change shows at
    /// once and is written back to the server in the background; where the
    /// server cannot keep a starred flag it stays on this device, and the host
    /// is told through a `FlagWriteBack` event when that is found out.
    pub fn set_message_flag(
        &self,
        email_id: &str,
        flag: MessageFlag,
        wanted: bool,
    ) -> Result<FlagChange, AppError> {
        // Keep the existing single-message IPC contract: local Sent copies
        // cannot carry server flags and are rejected as invalid targets.
        crate::accounts::validate_email_id(email_id)?;
        if email_id.starts_with(crate::mail::LOCAL_SENT_PREFIX) {
            return Err(AppError::validation("emailId"));
        }
        let (read, starred) = match flag {
            MessageFlag::Read => (Some(wanted), None),
            MessageFlag::Starred => (None, Some(wanted)),
        };
        let result = self
            .mail_flags(
                &[email_id.to_owned()],
                read,
                starred,
                crate::MailChangeSource::User,
            )?
            .into_iter()
            .next()
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
        result
            .is_read
            .or(result.is_starred)
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?
    }

    /// Hides the emails and deletes them on the server once the undo window
    /// passes: into the account's Trash, or for good when they already are in
    /// Trash or the account has none. Deleting for good is refused with
    /// `confirmationRequired` unless `confirmed_permanent` says the user agreed.
    pub fn delete_emails(
        &self,
        email_ids: &[String],
        confirmed_permanent: bool,
    ) -> Result<EmailDeletion, AppError> {
        self.delete_emails_partial(email_ids, confirmed_permanent, false)
    }

    /// Like [`Self::delete_emails`]; with `partial`, emails that cannot be
    /// deleted (not visible, already being deleted, from an old UID
    /// generation) are skipped and reported in `skipped_ids` instead of failing
    /// the batch. Every id skipped is `notFound`. The undo batch covers only
    /// the emails actually scheduled; a permanent deletion among them still
    /// needs `confirmed_permanent`.
    pub fn delete_emails_partial(
        &self,
        email_ids: &[String],
        confirmed_permanent: bool,
        partial: bool,
    ) -> Result<EmailDeletion, AppError> {
        let (_, deletion) = self.schedule_delete_emails_with_delay(
            email_ids,
            confirmed_permanent,
            partial,
            DELETE_UNDO_WINDOW,
        )?;
        Ok(deletion)
    }

    fn schedule_delete_emails_with_delay(
        &self,
        email_ids: &[String],
        confirmed_permanent: bool,
        partial: bool,
        delay: chrono::Duration,
    ) -> Result<(Vec<String>, EmailDeletion), AppError> {
        let mark_read_on_trash = self.mark_read_on_archive_or_delete();
        let scheduled = self.accounts()?.schedule_deletion_with_mark_read(
            email_ids,
            confirmed_permanent,
            partial,
            mark_read_on_trash,
            chrono::Utc::now(),
            delay,
        )?;
        Ok(self.finish_deletion(scheduled))
    }

    fn finish_deletion(
        &self,
        scheduled: crate::storage::deletions::ScheduledDeletion,
    ) -> (Vec<String>, EmailDeletion) {
        // The worker learns the due time and sleeps until then.
        for account_id in &scheduled.account_ids {
            if self.is_pop3(account_id) {
                // A POP3 account's device deletion runs in its own serial
                // round, after the undo window; the write-back loop never
                // serves it.
                self.pop3.start(account_id);
            } else {
                self.sync.changes_waiting(account_id);
            }
        }
        let deletion = EmailDeletion {
            batch_id: scheduled.batch_id,
            undo_until: scheduled
                .due_at
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            permanent: scheduled.permanent,
            skipped_ids: scheduled.skipped_ids,
        };
        (scheduled.account_ids, deletion)
    }

    /// Tool-layer Trash helper (`mail_trash`): schedules moving visible
    /// non-Trash messages into each account's Trash with a caller-specific
    /// delay (60s for MCP so `mail_undo` has a generous recovery window) and
    /// emits `MailStateChanged` so UI lists and unread counts update at once.
    pub(crate) fn delete_emails_for_tool(
        &self,
        email_ids: &[String],
        delay: chrono::Duration,
        source: crate::MailChangeSource,
    ) -> Result<EmailDeletion, AppError> {
        let (account_ids, deletion) =
            self.schedule_delete_emails_with_delay(email_ids, false, false, delay)?;
        let trashed_count = email_ids
            .iter()
            .filter(|id| !deletion.skipped_ids.contains(id))
            .count();
        let changed_count = u32::try_from(trashed_count).unwrap_or(u32::MAX);
        if changed_count > 0 {
            let trashed_ids: Vec<String> = email_ids
                .iter()
                .filter(|id| !deletion.skipped_ids.contains(id))
                .take(500)
                .cloned()
                .collect();
            self.events
                .emit(&CoreEvent::MailStateChanged(crate::MailStateChanged {
                    account_ids,
                    email_ids: trashed_ids,
                    source,
                    kind: crate::MailStateChangeKind::Flags,
                    changed_count,
                    undo_token: None,
                }));
        }
        Ok(deletion)
    }

    /// Moves emails to another folder of the same account. They show in the
    /// target at once. A server folder moves on the server once the undo
    /// window passes; a local folder (the account's own Trash, or a folder of
    /// the local container) is done at once. Either way the local email ids
    /// stay the same. See `storage::moves` for the rules.
    pub fn move_emails(
        &self,
        email_ids: &[String],
        target_folder_id: &str,
        partial: bool,
    ) -> Result<EmailMove, AppError> {
        let mode = if partial {
            crate::storage::moves::MoveMode::Partial
        } else {
            crate::storage::moves::MoveMode::All
        };
        self.move_emails_with_mode(email_ids, target_folder_id, mode)
    }

    pub(crate) fn move_emails_with_mode(
        &self,
        email_ids: &[String],
        target_folder_id: &str,
        mode: crate::storage::moves::MoveMode<'_>,
    ) -> Result<EmailMove, AppError> {
        let scheduled = self.accounts()?.schedule_move(
            email_ids,
            target_folder_id,
            mode,
            chrono::Utc::now(),
            DELETE_UNDO_WINDOW,
        )?;
        // Nothing is waiting on a server for a local move, so there is no
        // worker to wake and no window to take it back.
        if !scheduled.immediate {
            self.sync.changes_waiting(&scheduled.account_id);
        }
        Ok(EmailMove {
            batch_id: scheduled.batch_id,
            undo_until: scheduled
                .due_at
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            undoable: !scheduled.immediate,
            server_copies_gone: scheduled.server_copies_gone,
            skipped_ids: scheduled.skipped_ids,
        })
    }

    /// Tool-layer move helper: supports caller-specific queue delay (60s for
    /// built-in AI, 5s for MCP) and emits `MailStateChanged` so UI lists and
    /// folder counts update immediately.
    pub(crate) fn move_emails_for_tool(
        &self,
        email_ids: &[String],
        target_folder_id: &str,
        mode: crate::storage::moves::MoveMode<'_>,
        delay: chrono::Duration,
        source: crate::MailChangeSource,
    ) -> Result<EmailMove, AppError> {
        let scheduled = self.accounts()?.schedule_move(
            email_ids,
            target_folder_id,
            mode,
            chrono::Utc::now(),
            delay,
        )?;
        if !scheduled.immediate {
            self.sync.changes_waiting(&scheduled.account_id);
        } else {
            self.sync
                .notify_folders_changed(&scheduled.account_id, false);
        }
        let moved_ids: Vec<String> = email_ids
            .iter()
            .filter(|id| !scheduled.skipped_ids.contains(id))
            .take(500)
            .cloned()
            .collect();
        let changed_count = u32::try_from(moved_ids.len()).unwrap_or(u32::MAX);
        if changed_count > 0 {
            self.events
                .emit(&CoreEvent::MailStateChanged(crate::MailStateChanged {
                    account_ids: vec![scheduled.account_id.clone()],
                    email_ids: moved_ids,
                    source,
                    kind: crate::MailStateChangeKind::Flags,
                    changed_count,
                    undo_token: None,
                }));
        }
        Ok(EmailMove {
            batch_id: scheduled.batch_id,
            undo_until: scheduled
                .due_at
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            undoable: !scheduled.immediate,
            server_copies_gone: scheduled.server_copies_gone,
            skipped_ids: scheduled.skipped_ids,
        })
    }

    /// Resolves a folder's owning account, origin, role, and selectability on
    /// the read pool.
    pub(crate) fn folder_location(
        &self,
        folder_id: &str,
    ) -> Result<crate::storage::folders::FolderLocation, AppError> {
        self.read_accounts()?.folder_location(folder_id)
    }

    /// Resolves a saved account's backend kind on the read pool without
    /// deserializing connection rows or credentials.
    pub(crate) fn account_backend(
        &self,
        account_id: &str,
    ) -> Result<crate::accounts::backend::MailBackend, AppError> {
        self.read_accounts()?.account_backend(account_id)
    }

    pub(crate) fn account_capabilities(
        &self,
        account_id: &str,
    ) -> Result<crate::accounts::backend::BackendCapabilities, AppError> {
        self.read_accounts()?.account_capabilities(account_id)
    }

    /// Validates a remote folder creation request against cached folder state
    /// on the read pool without touching the server.
    pub(crate) fn prepare_remote_folder_create_check(
        &self,
        account_id: &str,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<crate::storage::folders::RemoteFolderCreatePlan, AppError> {
        self.read_accounts()?
            .prepare_remote_folder_create(account_id, name, parent_id)
    }

    /// Verify the original selection on the read pool after downloads, before
    /// acquiring the writer for the atomic copy.
    fn prepare_local_sources(
        &self,
        positions: Vec<crate::storage::bodies::BodyIdentity>,
    ) -> Result<Vec<crate::storage::local::CopySource>, AppError> {
        let reader = self.read_accounts()?;
        positions
            .into_iter()
            .map(|p| reader.storage().prepare_local_source(p))
            .collect()
    }

    /// Blocking tool-layer helper for `mail_save_to_local`: ensures each source
    /// message has a complete raw MIME body cached (downloading via the
    /// account's route when needed), atomically copies them into the target
    /// Local Folder without deleting originals, and emits `MailStateChanged`.
    pub(crate) fn save_emails_to_local_for_tool(
        &self,
        email_ids: &[String],
        target_folder_id: &str,
        target_account_id: &str,
        timeout: std::time::Duration,
        source: crate::MailChangeSource,
    ) -> Result<Vec<String>, crate::tools::ToolError> {
        use crate::mail::{BodyFailureCode, BodyState};
        use crate::sync::bodies::BlockingFetchError;
        use crate::tools::{ToolError, ToolErrorCode};

        let batch_deadline = std::time::Instant::now() + timeout.saturating_mul(3);
        let positions = {
            let reader = self.read_accounts()?;
            email_ids
                .iter()
                .map(|id| reader.body_identity(id))
                .collect::<Result<Vec<_>, _>>()?
        };
        for identity in &positions {
            let id = &identity.message_id;
            let needs_fetch = {
                let service = self.read_accounts().map_err(ToolError::from)?;
                let summary = service.email_summary(id).map_err(ToolError::from)?;
                if summary.body_state != BodyState::Ready {
                    true
                } else {
                    service
                        .body_cache(identity)
                        .map_err(ToolError::from)?
                        .is_none_or(|cached| cached.is_partial)
                }
            };
            if needs_fetch {
                let remaining = batch_deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return Err(ToolError::new(ToolErrorCode::DownloadTimeout));
                }
                let step_timeout = remaining.min(timeout);
                let detail = match self.fetch_body_full_blocking(id.clone(), step_timeout) {
                    Ok(detail) => detail,
                    Err(BlockingFetchError::Timeout) => {
                        return Err(ToolError::new(ToolErrorCode::DownloadTimeout));
                    }
                    Err(BlockingFetchError::Unavailable) => {
                        return Err(ToolError::new(ToolErrorCode::Unavailable));
                    }
                    Err(BlockingFetchError::App(error)) => {
                        return Err(match error.code {
                            ErrorCode::NotFound => ToolError::new(ToolErrorCode::NotFound),
                            ErrorCode::Authentication
                            | ErrorCode::SignInRequired
                            | ErrorCode::ProviderPolicy
                            | ErrorCode::CredentialUntrusted
                            | ErrorCode::CredentialMissing => {
                                ToolError::new(ToolErrorCode::AuthRequired)
                            }
                            _ => ToolError::new(ToolErrorCode::DownloadFailed),
                        });
                    }
                };
                if detail.body.is_none() || detail.summary.body_state != BodyState::Ready {
                    return Err(ToolError::new(match detail.body_failure {
                        Some(BodyFailureCode::TooLarge) => ToolErrorCode::BodyTooLarge,
                        Some(BodyFailureCode::Stale) => ToolErrorCode::NotFound,
                        _ => ToolErrorCode::DownloadFailed,
                    }));
                }
            }
        }
        let sources = self.prepare_local_sources(positions)?;
        let copied_ids = self
            .accounts()?
            .storage_mut()
            .commit_local_copies(target_folder_id, &sources, false, || false)?
            .ids;
        self.sync.notify_folders_changed(target_account_id, false);
        let changed_count = u32::try_from(copied_ids.len()).unwrap_or(u32::MAX);
        if changed_count > 0 {
            self.events
                .emit(&CoreEvent::MailStateChanged(crate::MailStateChanged {
                    account_ids: vec![target_account_id.to_owned()],
                    email_ids: copied_ids.iter().take(500).cloned().collect(),
                    source,
                    kind: crate::MailStateChangeKind::Flags,
                    changed_count,
                    undo_token: None,
                }));
        }
        Ok(copied_ids)
    }

    /// Takes back a move from [`MailxCore::move_emails`]; its emails show in
    /// their source folder again. Refused with `alreadyMoving` once the server
    /// work began.
    pub fn undo_move(&self, batch_id: &str) -> Result<(), AppError> {
        let account_id = self.accounts()?.cancel_move(batch_id)?;
        self.rethread_notify.notify_one();
        self.sync.changes_waiting(&account_id);
        Ok(())
    }

    /// Tool-layer move undo (`mail_undo`): checks account scope inside the
    /// storage transaction, cancels the queued move batch, wakes sync, emits
    /// `MailStateChanged`, and returns `(account_id, restored_email_ids)`.
    pub(crate) fn undo_move_for_tool(
        &self,
        batch_id: &str,
        scope: &crate::tools::AccountScope,
        source: crate::MailChangeSource,
    ) -> Result<(String, Vec<String>), AppError> {
        let (account_id, restored_ids) = self
            .accounts()?
            .cancel_move_for_accounts(batch_id, |aid| scope.permits(aid))?;
        self.sync.changes_waiting(&account_id);
        let changed_count = u32::try_from(restored_ids.len()).unwrap_or(u32::MAX);
        if changed_count > 0 {
            self.events
                .emit(&CoreEvent::MailStateChanged(crate::MailStateChanged {
                    account_ids: vec![account_id.clone()],
                    email_ids: restored_ids.iter().take(500).cloned().collect(),
                    source,
                    kind: crate::MailStateChangeKind::Flags,
                    changed_count,
                    undo_token: None,
                }));
        }
        Ok((account_id, restored_ids))
    }

    /// Copies complete messages into a local folder. A body that is not cached
    /// is downloaded whole first, so the copy keeps the original MIME with all
    /// its attachments and inline images. With `delete_original`, the originals
    /// are deleted after the copies exist (five-second undo); mail already in
    /// Trash is refused with `confirmationRequired` because that would be a
    /// permanent deletion.
    pub async fn save_emails_to_local(
        &self,
        email_ids: &[String],
        target_folder_id: &str,
        delete_original: bool,
    ) -> Result<crate::mail::LocalFolderSave, AppError> {
        if email_ids.is_empty() || email_ids.len() > 500 {
            return Err(AppError::new(ErrorCode::Validation));
        }
        crate::accounts::validate_uuid(target_folder_id, "targetFolderId")?;
        let target = target_folder_id.to_owned();
        let mut seen = std::collections::HashSet::new();
        let ids = email_ids
            .iter()
            .filter(|id| seen.insert(*id))
            .cloned()
            .collect::<Vec<_>>();
        let positions = {
            let reader = self.read_accounts()?;
            if delete_original
                && reader
                    .message_folder_roles(&ids)?
                    .iter()
                    .any(|role| role == "trash")
            {
                return Err(AppError::new(ErrorCode::ConfirmationRequired));
            }
            ids.iter()
                .map(|id| reader.body_identity(id))
                .collect::<Result<Vec<_>, _>>()?
        };
        for id in &ids {
            self.bodies.fetch_full(id.clone()).await?;
        }
        // Dropping the caller before publication or before scheduling must not
        // turn a queued blocking closure into an unattended delete.
        let interest = std::sync::Arc::new(());
        let active = std::sync::Arc::downgrade(&interest);
        let (sources, copied_ids, target, active) = self
            .run_transfer_blocking(move |core| {
                let sources = core.prepare_local_sources(positions)?;
                if active.strong_count() == 0 {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                let copied = core.accounts()?.storage_mut().commit_local_copies(
                    &target,
                    &sources,
                    false,
                    || active.strong_count() == 0,
                )?;
                Ok((sources, copied.ids, target, active))
            })
            .await?;
        let deletion = if delete_original {
            let copies = copied_ids.clone();
            let result = self
                .run_transfer_blocking(move |core| {
                    {
                        let reader = core.read_accounts()?;
                        for (source, copy) in sources.iter().zip(&copies) {
                            source.verify_copy(reader.storage(), &target, copy)?;
                        }
                    }
                    let mark_read = core.mark_read_on_archive_or_delete();
                    let mut service = core.accounts()?;
                    if active.strong_count() == 0 {
                        return Err(AppError::new(ErrorCode::Conflict));
                    }
                    service.storage_mut().schedule_checked_deletion(
                        &ids,
                        false,
                        false,
                        mark_read,
                        (chrono::Utc::now(), DELETE_UNDO_WINDOW),
                        Some(crate::storage::local::SavedCopies {
                            sources: &sources,
                            copies: &copies,
                            target: &target,
                            cancelled: &|| active.strong_count() == 0,
                        }),
                    )
                })
                .await;
            result.ok().map(|s| self.finish_deletion(s).1)
        } else {
            None
        };
        drop(interest);
        Ok(crate::mail::LocalFolderSave {
            copied_ids,
            deletion_failed: delete_original && deletion.is_none(),
            deletion,
        })
    }

    /// Archives inbox emails on this device only; nothing is sent to the
    /// server. Every id must be a visible inbox message, or none is archived
    /// (`notFound`); 1 to 500 distinct ids (`validation`).
    pub fn mail_archive(&self, email_ids: &[String]) -> Result<(), AppError> {
        self.change_email_archive(email_ids, true, crate::MailChangeSource::User)
            .map(|_| ())
    }

    /// Takes emails back into the inbox; the same rules as
    /// [`MailxCore::mail_archive`].
    pub fn unarchive_emails(&self, email_ids: &[String]) -> Result<(), AppError> {
        self.change_email_archive(email_ids, false, crate::MailChangeSource::User)
            .map(|_| ())
    }

    /// Takes back a deletion from [`MailxCore::delete_emails`] and shows its
    /// emails again. Refused with `alreadyDeleting` once the server work began.
    pub fn undo_delete(&self, batch_id: &str) -> Result<(), AppError> {
        let account_ids = self.accounts()?.cancel_deletion(batch_id)?;
        for account_id in &account_ids {
            self.sync.changes_waiting(account_id);
        }
        Ok(())
    }

    /// Tool-layer trash undo (`mail_undo`): checks account scope inside the
    /// storage transaction, cancels the queued deletion batch, wakes sync,
    /// emits `MailStateChanged`, and returns `(account_ids, restored_email_ids)`.
    pub(crate) fn undo_delete_for_tool(
        &self,
        batch_id: &str,
        scope: &crate::tools::AccountScope,
        source: crate::MailChangeSource,
    ) -> Result<(Vec<String>, Vec<String>), AppError> {
        let (account_ids, restored_ids) = self
            .accounts()?
            .cancel_deletion_for_accounts(batch_id, |aid| scope.permits(aid))?;
        for account_id in &account_ids {
            if self.is_pop3(account_id) {
                self.pop3.start(account_id);
            } else {
                self.sync.changes_waiting(account_id);
            }
        }
        let changed_count = u32::try_from(restored_ids.len()).unwrap_or(u32::MAX);
        if changed_count > 0 {
            self.events
                .emit(&CoreEvent::MailStateChanged(crate::MailStateChanged {
                    account_ids: account_ids.clone(),
                    email_ids: restored_ids.iter().take(500).cloned().collect(),
                    source,
                    kind: crate::MailStateChangeKind::Flags,
                    changed_count,
                    undo_token: None,
                }));
        }
        Ok((account_ids, restored_ids))
    }

    /// Creates a blank or pre-filled draft. `default_account_id` is the
    /// `compose.defaultAccountId` setting, which the host reads from its
    /// settings store; it only applies when the request names no account.
    pub fn draft_create(
        &self,
        request: CreateDraftRequest,
        default_account_id: &str,
    ) -> Result<Draft, AppError> {
        self.create_draft_with_origin(request, default_account_id, DraftOrigin::User)
    }

    fn signature_divider(&self) -> bool {
        self.settings
            .read()
            .ok()
            .and_then(|s| s.get().ok())
            .map_or_else(
                || crate::settings::ComposeSettings::default().signature_divider,
                |snap| snap.settings.compose.signature_divider,
            )
    }

    fn default_compose_account_id(&self) -> String {
        self.settings
            .read()
            .ok()
            .and_then(|s| s.get().ok())
            .map(|snap| snap.settings.compose.default_account_id)
            .unwrap_or_default()
    }

    fn record_compose_failure(
        &self,
        stage: crate::diagnostics::ComposeDiagnosticStage,
        code: ErrorCode,
    ) {
        if let Some(sink) = self.events.diagnostics() {
            sink(crate::diagnostics::DiagnosticEvent::ComposeOpenFailure { stage, code });
        }
    }

    /// Like [`Self::draft_create`], recording who created the draft. Only host
    /// code (such as the MCP tool layer) can choose the origin: requests carry
    /// none, so the IPC cannot claim `Mcp`.
    pub fn create_draft_with_origin(
        &self,
        request: CreateDraftRequest,
        default_account_id: &str,
        origin: DraftOrigin,
    ) -> Result<Draft, AppError> {
        let signature_divider = self.signature_divider();
        let draft = match self.accounts()?.draft_create_with_divider(
            request,
            default_account_id,
            origin,
            signature_divider,
        ) {
            Ok(draft) => draft,
            Err(error) => {
                self.record_compose_failure(
                    crate::diagnostics::ComposeDiagnosticStage::CreateDraft,
                    error.code,
                );
                return Err(error);
            }
        };
        self.announce_draft(&draft, DraftChange::Created);
        Ok(draft)
    }

    fn announce_draft(&self, draft: &Draft, change: DraftChange) {
        self.events.emit(&CoreEvent::DraftChanged(DraftChanged {
            draft_id: draft.id.clone(),
            account_id: draft.account_id.clone(),
            change,
        }));
    }

    /// Creates a reply, reply-all or forward draft from a message whose body
    /// is cached. Never downloads: an uncached body is `BodyNotCached`, and the
    /// caller fetches it with `fetch_body` first.
    pub fn create_draft_from(&self, request: CreateDraftFromRequest) -> Result<Draft, AppError> {
        self.create_draft_from_localized(request, crate::SupportedLocale::ZhCn)
    }

    /// The host supplies language only for newly generated quote text. Replayed
    /// mutation ids return the original draft without rewriting its contents.
    pub fn create_draft_from_localized(
        &self,
        request: CreateDraftFromRequest,
        locale: crate::SupportedLocale,
    ) -> Result<Draft, AppError> {
        self.create_draft_from_with_origin(request, locale, DraftOrigin::User, None)
    }

    /// Like `create_draft_from_localized` for callers that are not the user
    /// at the composer. `intro_html` is the caller's own text, placed above
    /// the quoted original and sanitized with the rest of the body.
    pub fn create_draft_from_with_origin(
        &self,
        request: CreateDraftFromRequest,
        locale: crate::SupportedLocale,
        origin: DraftOrigin,
        intro_html: Option<&str>,
    ) -> Result<Draft, AppError> {
        Ok(self
            .create_draft_from_reporting(request, locale, origin, intro_html)?
            .0)
    }

    /// `create_draft_from_with_origin`, also saying whether the original had to
    /// be cut short to fit the quote budget, so a caller can tell the user.
    pub fn create_draft_from_reporting(
        &self,
        request: CreateDraftFromRequest,
        locale: crate::SupportedLocale,
        origin: DraftOrigin,
        intro_html: Option<&str>,
    ) -> Result<(Draft, bool), AppError> {
        self.create_draft_from_reporting_scoped(
            request,
            locale,
            origin,
            intro_html,
            &crate::accounts::ReplyDraftOverrides::default(),
            None,
            None,
        )
    }

    /// Like [`Self::create_draft_from_reporting`], restricting fallback sender
    /// resolution for non-sendable source accounts to `permitted_accounts` when
    /// supplied (for scoped MCP / assistant grants) and applying optional
    /// recipient/subject `overrides` atomically in the same transaction.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_draft_from_reporting_scoped(
        &self,
        request: CreateDraftFromRequest,
        locale: crate::SupportedLocale,
        origin: DraftOrigin,
        intro_html: Option<&str>,
        overrides: &crate::accounts::ReplyDraftOverrides,
        default_account_override: Option<&str>,
        permitted_accounts: Option<&[String]>,
    ) -> Result<(Draft, bool), AppError> {
        let result = self.create_draft_from_reporting_inner(
            request,
            locale,
            origin,
            intro_html,
            overrides,
            default_account_override,
            permitted_accounts,
        );
        if let Err(ref error) = result
            && error.code != ErrorCode::BodyNotCached
        {
            self.record_compose_failure(
                crate::diagnostics::ComposeDiagnosticStage::CreateDraftFrom,
                error.code,
            );
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn create_draft_from_reporting_inner(
        &self,
        request: CreateDraftFromRequest,
        locale: crate::SupportedLocale,
        origin: DraftOrigin,
        intro_html: Option<&str>,
        overrides: &crate::accounts::ReplyDraftOverrides,
        default_account_override: Option<&str>,
        permitted_accounts: Option<&[String]>,
    ) -> Result<(Draft, bool), AppError> {
        let default_account_id = default_account_override
            .map(str::to_owned)
            .unwrap_or_else(|| self.default_compose_account_id());
        let mut source = self.accounts()?.draft_source(
            &request,
            &default_account_id,
            permitted_accounts,
            intro_html,
            overrides,
        )?;
        let mut deferred_attachments = false;
        // A forward and an edit-as-new draft carry the original's attachments
        // and inline images, which a partial body cache does not hold.
        if matches!(source, crate::accounts::DraftSource::Fresh { .. })
            && matches!(
                request.kind,
                crate::DraftKind::Forward | crate::DraftKind::New
            )
        {
            let (partial, cannot_upgrade) = {
                let service = self.read_accounts()?;
                let identity = service.body_identity(&request.email_id)?;
                (
                    service.body_is_partial(&identity)?,
                    identity
                        .size
                        .is_some_and(|size| size > crate::mail::render::MAX_MESSAGE_BYTES as u64),
                )
            };
            if partial && !cannot_upgrade {
                self.ensure_full_body_blocking(&request.email_id)?;
                source = self.accounts()?.draft_source(
                    &request,
                    &default_account_id,
                    permitted_accounts,
                    intro_html,
                    overrides,
                )?;
            }
            // Above the bound a whole-message upgrade cannot succeed: forward
            // from the partial body and fetch its deferred attachments below.
            deferred_attachments = partial && cannot_upgrade;
        }
        let (detail, send_account_id, account_address, message_id, raw, envelope_recipients) =
            match source {
                crate::accounts::DraftSource::Existing(draft) => return Ok((*draft, false)),
                crate::accounts::DraftSource::Fresh {
                    detail,
                    send_account_id,
                    account_address,
                    message_id,
                    raw,
                    envelope_recipients,
                } => (
                    *detail,
                    send_account_id,
                    account_address,
                    message_id,
                    raw,
                    envelope_recipients,
                ),
            };
        // The raw message is read and parsed without holding the store lock.
        let raw = match raw {
            Some((blobs, blob)) => blobs.read(&blob)?,
            None => Vec::new(),
        };
        let mut headers = crate::drafts::compose::parse_headers(&raw, message_id);
        // For edit-as-new on a `local-sent:` copy, explicit envelope recipients
        // supply Bcc addresses omitted from the frozen MIME; `compose` fills
        // To/Cc first so only remaining Bcc addresses are kept.
        if request.kind == crate::DraftKind::New {
            headers.bcc.extend(envelope_recipients);
        }
        // A forward and an edit-as-new draft carry the original files over
        // (sending.md section 16.8). Only this first creation prefills; a
        // replay returned above adds nothing.
        let forwarded = match request.kind {
            crate::DraftKind::Forward | crate::DraftKind::New => {
                let blobs = self.accounts()?.body_blobs();
                let mut files = if deferred_attachments {
                    let email_id = request.email_id.clone();
                    crate::drafts::attachments::forwarded_files_with_deferred(
                        &raw,
                        &blobs,
                        |part_index| self.deferred_attachment_blocking(&email_id, part_index),
                    )?
                } else {
                    crate::drafts::attachments::forwarded_files(&raw, &blobs)?
                };
                // The images it referenced come along too, under new IDs
                // (sending.md 16.11.11).
                let address = account_address.clone();
                files.extend(crate::drafts::attachments::forwarded_inline_files(
                    &raw,
                    &blobs,
                    || crate::smtp::message::new_content_id(&address),
                )?);
                files
            }
            _ => Vec::new(),
        };
        let signature_divider = self.signature_divider();
        let (draft, truncated) = self.accounts()?.create_draft_from_source(
            &request,
            &crate::accounts::SourceMessage {
                detail: &detail,
                headers: &headers,
                forwarded: &forwarded,
                signature_divider,
                send_account_id: &send_account_id,
            },
            crate::accounts::local_offset(),
            locale,
            origin,
            intro_html,
            overrides,
        )?;
        self.announce_draft(&draft, DraftChange::Created);
        Ok((draft, truncated))
    }

    pub fn get_draft(&self, id: &str) -> Result<Draft, AppError> {
        self.read_accounts()?.get_draft(id)
    }

    /// Newest first; optionally only one account's drafts.
    pub fn draft_list(&self, account_id: Option<&str>) -> Result<Vec<DraftSummary>, AppError> {
        self.read_accounts()?.draft_list(account_id)
    }

    pub fn draft_update(&self, request: UpdateDraftRequest) -> Result<Draft, AppError> {
        let draft = self.accounts()?.draft_update(request)?;
        self.announce_draft(&draft, DraftChange::Updated);
        Ok(draft)
    }

    pub fn signatures_state(&self) -> Result<crate::SignaturesState, AppError> {
        self.read_accounts()?.signatures_state()
    }

    pub fn save_signature(
        &self,
        request: crate::SaveSignatureRequest,
    ) -> Result<crate::SignaturesState, AppError> {
        let explicit_id = request.id.clone();
        let (before_ids, state) = {
            let mut accounts = self.accounts()?;
            let before: std::collections::HashSet<String> = accounts
                .signatures_state()?
                .signatures
                .into_iter()
                .map(|s| s.id)
                .collect();
            let state = accounts.save_signature(request)?;
            (before, state)
        };
        if let Some(id) = explicit_id {
            self.notify_e2ee_dirty(crate::e2ee_sync::model::record_kinds::SIGNATURE, &id, false);
        } else {
            for sig in &state.signatures {
                if !before_ids.contains(&sig.id) {
                    self.notify_e2ee_dirty(
                        crate::e2ee_sync::model::record_kinds::SIGNATURE,
                        &sig.id,
                        false,
                    );
                }
            }
        }
        Ok(state)
    }

    pub fn delete_signature(&self, id: &str) -> Result<crate::SignaturesState, AppError> {
        let state = self.accounts()?.delete_signature(id)?;
        self.notify_e2ee_dirty(crate::e2ee_sync::model::record_kinds::SIGNATURE, id, true);
        Ok(state)
    }

    pub fn set_default_signature(
        &self,
        request: crate::SetDefaultSignatureRequest,
    ) -> Result<crate::SignaturesState, AppError> {
        let reply_selection = request.reply_selection.clone();
        let (before_defaults, state) = {
            let mut accounts = self.accounts()?;
            let before: std::collections::HashSet<String> = accounts
                .signatures_state()?
                .signatures
                .into_iter()
                .filter(|s| s.is_default)
                .map(|s| s.id)
                .collect();
            let state = accounts.set_default_signature(request)?;
            (before, state)
        };
        if let Some(reply) = reply_selection {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SIGNATURE_REPLY_BINDING,
                "global:default",
                matches!(
                    reply,
                    crate::drafts::signatures::GlobalReplySignatureMode::FollowNew
                ),
            );
        } else {
            for sig in &state.signatures {
                if sig.is_default != before_defaults.contains(&sig.id) {
                    self.notify_e2ee_dirty(
                        crate::e2ee_sync::model::record_kinds::SIGNATURE,
                        &sig.id,
                        false,
                    );
                }
            }
        }
        Ok(state)
    }

    pub fn set_account_default_signature(
        &self,
        request: crate::SetAccountSignatureRequest,
    ) -> Result<crate::SignaturesState, AppError> {
        let acct = request.account_id.clone();
        let selection = request.selection.clone();
        let reply_selection = request.reply_selection.clone();
        let state = self.accounts()?.set_account_default_signature(request)?;
        if let Some(sel) = selection {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SIGNATURE_BINDING,
                &format!("account:{acct}"),
                matches!(
                    sel,
                    crate::drafts::signatures::AccountSignatureMode::FollowDefault
                ),
            );
        }
        if let Some(reply_sel) = reply_selection {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SIGNATURE_REPLY_BINDING,
                &format!("account:{acct}"),
                matches!(
                    reply_sel,
                    crate::drafts::signatures::AccountReplySignatureMode::Auto
                ),
            );
        }
        Ok(state)
    }

    pub fn prepare_signature_image(
        &self,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<(crate::StagedSignatureImage, String, Vec<u8>), AppError> {
        self.accounts()?.prepare_signature_image(file_name, bytes)
    }

    pub fn signature_image_preview(
        &self,
        signature_id: &str,
        image_id: &str,
    ) -> Result<(String, Vec<u8>), AppError> {
        self.accounts()?
            .signature_image_preview(signature_id, image_id)
    }

    pub fn draft_apply_signature(
        &self,
        request: crate::ApplyDraftSignatureRequest,
    ) -> Result<Draft, AppError> {
        let signature_divider = self.signature_divider();
        let draft = self
            .accounts()?
            .draft_apply_signature_with_divider(request, signature_divider)?;
        self.announce_draft(&draft, DraftChange::Updated);
        Ok(draft)
    }

    pub fn templates_state(&self) -> Result<crate::TemplatesState, AppError> {
        self.accounts()?.templates_state()
    }

    pub fn save_template(
        &self,
        request: crate::SaveTemplateRequest,
    ) -> Result<crate::TemplatesState, AppError> {
        let explicit_id = request.id.clone();
        let (before_ids, state) = {
            let mut accounts = self.accounts()?;
            let before: std::collections::HashSet<String> = accounts
                .templates_state()?
                .templates
                .into_iter()
                .map(|t| t.id)
                .collect();
            let state = accounts.save_template(request)?;
            (before, state)
        };
        if let Some(id) = explicit_id {
            self.notify_e2ee_dirty(crate::e2ee_sync::model::record_kinds::TEMPLATE, &id, false);
        } else {
            for tmpl in &state.templates {
                if !before_ids.contains(&tmpl.id) {
                    self.notify_e2ee_dirty(
                        crate::e2ee_sync::model::record_kinds::TEMPLATE,
                        &tmpl.id,
                        false,
                    );
                }
            }
        }
        Ok(state)
    }

    pub fn save_template_from_draft(
        &self,
        request: crate::SaveTemplateFromDraftRequest,
    ) -> Result<crate::TemplatesState, AppError> {
        let (before_ids, state) = {
            let mut accounts = self.accounts()?;
            let before: std::collections::HashSet<String> = accounts
                .templates_state()?
                .templates
                .into_iter()
                .map(|t| t.id)
                .collect();
            let state = accounts.save_template_from_draft(request)?;
            (before, state)
        };
        for tmpl in &state.templates {
            if !before_ids.contains(&tmpl.id) {
                self.notify_e2ee_dirty(
                    crate::e2ee_sync::model::record_kinds::TEMPLATE,
                    &tmpl.id,
                    false,
                );
            }
        }
        Ok(state)
    }

    pub fn delete_template(&self, id: &str) -> Result<crate::TemplatesState, AppError> {
        let state = self.accounts()?.delete_template(id)?;
        self.notify_e2ee_dirty(crate::e2ee_sync::model::record_kinds::TEMPLATE, id, true);
        Ok(state)
    }

    pub fn set_default_template(
        &self,
        request: crate::SetDefaultTemplateRequest,
    ) -> Result<crate::TemplatesState, AppError> {
        let kind_str = match request.kind {
            crate::DraftKind::New => "new",
            crate::DraftKind::Reply => "reply",
            crate::DraftKind::ReplyAll => "replyAll",
            crate::DraftKind::Forward => "forward",
        };
        let deleted = request.template_id.is_none();
        let state = self.accounts()?.set_default_template(request)?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::TEMPLATE_BINDING,
            &format!("default:global:{kind_str}"),
            deleted,
        );
        Ok(state)
    }

    pub fn set_account_default_template(
        &self,
        request: crate::SetAccountTemplateRequest,
    ) -> Result<crate::TemplatesState, AppError> {
        let acct = request.account_id.clone();
        let kind_str = match request.kind {
            crate::DraftKind::New => "new",
            crate::DraftKind::Reply => "reply",
            crate::DraftKind::ReplyAll => "replyAll",
            crate::DraftKind::Forward => "forward",
        };
        let deleted = matches!(request.selection, crate::AccountTemplateMode::FollowDefault);
        let state = self.accounts()?.set_account_default_template(request)?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::TEMPLATE_BINDING,
            &format!("account:{acct}:{kind_str}"),
            deleted,
        );
        Ok(state)
    }

    /// Stores a file picked for a template (read by the host).
    pub fn prepare_template_attachment(
        &self,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<crate::StagedTemplateAttachment, AppError> {
        self.accounts()?
            .prepare_template_attachment(file_name, bytes)
    }

    pub fn template_image_preview(
        &self,
        template_id: &str,
        image_id: &str,
    ) -> Result<(String, Vec<u8>), AppError> {
        self.accounts()?
            .template_image_preview(template_id, image_id)
    }

    pub fn draft_apply_template(
        &self,
        request: crate::ApplyDraftTemplateRequest,
    ) -> Result<Draft, AppError> {
        let draft = self.accounts()?.draft_apply_template(request)?;
        self.announce_draft(&draft, DraftChange::Updated);
        Ok(draft)
    }

    /// Attaches `bytes` (read by the host) to a draft as `request.file_name`.
    pub fn add_attachment(
        &self,
        request: AddAttachmentRequest,
        bytes: &[u8],
    ) -> Result<Draft, AppError> {
        self.add_attachment_with_origin(request, bytes, false, AttachmentOrigin::User)
    }

    /// The trusted host supplies the attachment's origin.
    pub fn add_attachment_with_origin(
        &self,
        request: AddAttachmentRequest,
        bytes: &[u8],
        inline: bool,
        origin: AttachmentOrigin,
    ) -> Result<Draft, AppError> {
        let draft = self
            .accounts()?
            .add_attachment_with_origin(request, bytes, origin, inline)?;
        self.announce_draft(&draft, DraftChange::Updated);
        Ok(draft)
    }

    /// Whether `add_inline_images` would accept these bytes, so a caller can
    /// attach the ones it refuses instead of failing the whole batch.
    pub fn inline_image_supported(bytes: &[u8]) -> bool {
        crate::accounts::inline_image_supported(bytes)
    }

    /// Stores several pictures as inline images of a draft, all or nothing,
    /// in one revision step and with one draft-updated event. The body is not
    /// changed; the host inserts `<img src="cid:{contentId}">` for each
    /// returned image (input order) and saves the draft. A file that is not a
    /// supported image fails the whole batch with `unsupportedImage`.
    pub fn add_inline_images(
        &self,
        draft_id: &str,
        expected_revision: u32,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<(Draft, Vec<InlineImage>), AppError> {
        let (draft, images) =
            self.accounts()?
                .add_inline_images(draft_id, expected_revision, files)?;
        self.announce_draft(&draft, DraftChange::Updated);
        Ok((draft, images))
    }

    /// Media type and bytes the editor may show for an inline image.
    pub fn inline_image_preview(
        &self,
        draft_id: &str,
        attachment_id: &str,
    ) -> Result<(String, Vec<u8>), AppError> {
        self.accounts()?
            .inline_image_preview(draft_id, attachment_id)
    }

    /// Summary metadata and raw bytes of a non-inline draft attachment for host preview.
    pub fn draft_attachment_content(
        &self,
        draft_id: &str,
        attachment_id: &str,
    ) -> Result<(crate::DraftAttachmentSummary, Vec<u8>), AppError> {
        self.read_accounts()?
            .draft_attachment_content(draft_id, attachment_id)
    }

    pub fn remove_attachment(&self, request: RemoveAttachmentRequest) -> Result<Draft, AppError> {
        let draft = self.accounts()?.remove_attachment(request)?;
        self.announce_draft(&draft, DraftChange::Updated);
        Ok(draft)
    }

    pub fn attachment_policy(&self, account_id: &str) -> Result<AttachmentPolicy, AppError> {
        self.read_accounts()?.attachment_policy(account_id)
    }

    /// Whether the draft is queued or being sent.
    pub fn draft_locked(&self, id: &str) -> Result<bool, AppError> {
        self.read_accounts()?.draft_locked(id)
    }

    /// Deletes the draft only if it is still at `expected_revision`;
    /// otherwise `Conflict`. Used by callers that did not just read it
    /// themselves in the interactive UI.
    pub fn delete_draft_at_revision(
        &self,
        id: &str,
        expected_revision: u32,
    ) -> Result<(), AppError> {
        // One service lock covers the check and the delete: every draft save
        // takes the same lock, so none can land in between.
        let draft = {
            let mut service = self.accounts()?;
            let draft = service.get_draft(id)?;
            if draft.revision != expected_revision {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            service.draft_delete(id)?;
            draft
        };
        self.announce_draft(&draft, DraftChange::Deleted);
        Ok(())
    }

    pub fn draft_delete(&self, id: &str) -> Result<(), AppError> {
        let draft = self.accounts()?.get_draft(id)?;
        self.accounts()?.draft_delete(id)?;
        self.announce_draft(&draft, DraftChange::Deleted);
        Ok(())
    }

    /// Queues a draft for sending: the MIME is built now from the draft and the
    /// account's current sender, the draft is locked, and the account's worker
    /// sends it once `undo_send_seconds` (from `compose.undoSendSeconds`; one
    /// of 0, 5, 10, 20, 30, 60) have passed. The user's composer (a window, or the
    /// main window's inline composer) and authorized MCP/model callers may
    /// queue mail.
    pub fn queue_send(
        &self,
        caller: Caller,
        request: QueueSendRequest,
        undo_send_seconds: u32,
    ) -> Result<OutboxItem, AppError> {
        self.queue_send_scoped(caller, request, undo_send_seconds, None)
    }

    /// Queues within a host-supplied account grant, including idempotent replays.
    pub fn queue_send_scoped(
        &self,
        // Every principal may queue: the composer window and the main window's
        // inline composer are the user at the keyboard; MCP / model callers are
        // checked against their grant by the tool layer and `allowed_accounts`.
        caller: Caller,
        request: QueueSendRequest,
        undo_send_seconds: u32,
        allowed_accounts: Option<&[String]>,
    ) -> Result<OutboxItem, AppError> {
        // The store lock is held to read the draft and again to commit; reading
        // attachment blobs and building the MIME happen in between, without it.
        let now = self.outbox.now();
        let plan = self.accounts()?.prepare_send_scoped(
            &request,
            undo_send_seconds,
            now,
            allowed_accounts,
        )?;
        let (item, locked, resolved_reminder) = match plan {
            SendPlan::Replay(item) => (*item, None, false),
            SendPlan::Build(build) => {
                let frozen = build.freeze()?;
                self.accounts()?.commit_send_scoped(
                    &request,
                    undo_send_seconds,
                    &build,
                    frozen,
                    self.outbox.now(),
                    allowed_accounts,
                )?
            }
        };
        if let Some(locked) = locked {
            if !matches!(caller, Caller::Composer | Caller::MainWindow) {
                self.outbox.mark_non_ui(&item.id);
            }
            self.outbox
                .shared
                .announce(vec![Changed::plain(item.clone(), Some(locked))]);
            self.outbox.wake(&item.account_id);
            if request.watch_reply_until.is_some() || resolved_reminder {
                self.snooze.wake();
                self.events
                    .emit(&CoreEvent::MailStateChanged(crate::MailStateChanged {
                        account_ids: vec![item.account_id.clone()],
                        email_ids: vec![format!("{}{}", crate::LOCAL_SENT_PREFIX, item.id)],
                        source: crate::MailChangeSource::User,
                        kind: if request.watch_reply_until.is_some() {
                            crate::MailStateChangeKind::WatchReply
                        } else {
                            crate::MailStateChangeKind::ReminderDismissed
                        },
                        changed_count: 1,
                        undo_token: None,
                    }));
            }
        }
        Ok(item)
    }

    pub(crate) fn replay_send_scoped(
        &self,
        request: &QueueSendRequest,
        allowed_accounts: Option<&[String]>,
    ) -> Result<Option<OutboxItem>, AppError> {
        self.accounts()?
            .replay_send_scoped(request, allowed_accounts)
    }

    /// Bounded queue query with scope and state filters applied before paging.
    pub fn list_outbox_page(
        &self,
        account_ids: Option<&[String]>,
        states: Option<&[OutboxState]>,
        before: Option<(&str, &str)>,
        limit: u32,
    ) -> Result<Vec<OutboxItem>, AppError> {
        self.read_accounts()?
            .list_outbox_page(account_ids, states, before, limit)
    }

    /// Queue items, newest first. Without `include_all` only those that need
    /// attention or time: queued, sending, failed and unsettled unknown.
    pub fn list_outbox(
        &self,
        account_id: Option<&str>,
        include_all: bool,
    ) -> Result<Vec<OutboxItem>, AppError> {
        self.read_accounts()?.list_outbox(account_id, include_all)
    }

    pub fn outbox_read(&self, id: &str) -> Result<OutboxItem, AppError> {
        self.read_accounts()?.outbox_read(id)
    }

    /// Undo send. Succeeds only while the item is still `queued`; once the
    /// worker has started it the answer is `AlreadySending`.
    pub fn outbox_cancel(&self, id: &str) -> Result<OutboxItem, AppError> {
        let changed = self.accounts()?.outbox_cancel(id, self.outbox.now())?;
        let item = changed.item.clone();
        self.outbox.shared.announce(vec![changed]);
        self.outbox.wake(&item.account_id);
        Ok(item)
    }

    /// Deletes a `failed` item from the outbox together with its draft (and
    /// that draft's other failed and canceled items); an item whose draft is
    /// already gone is removed alone. Announces the draft deletion only: an
    /// outbox event for the removed row would read as a fresh failure.
    pub fn outbox_delete_failed(&self, id: &str) -> Result<(), AppError> {
        if let Some(draft) = self.accounts()?.outbox_delete_failed(id)? {
            self.events.emit(&CoreEvent::DraftChanged(draft));
        }
        Ok(())
    }

    /// Atomically deletes an unsent (`queued` or `failed`) outbox item together
    /// with its draft (and that draft's dead sends). Fails with `alreadySending`
    /// if the worker already started submitting it.
    pub fn outbox_delete(&self, id: &str) -> Result<(), AppError> {
        let (draft, wake_account) = self.accounts()?.outbox_delete(id, self.outbox.now())?;
        if let Some(draft) = draft {
            self.events.emit(&CoreEvent::DraftChanged(draft));
        }
        if let Some(account_id) = wake_account {
            self.outbox.wake(&account_id);
        }
        Ok(())
    }

    /// Sends a `queued` item immediately, clearing any scheduled send time and
    /// rewriting the frozen MIME `Date` header to `now` when the item has not
    /// yet been attempted.
    pub fn outbox_send_now(&self, id: &str) -> Result<OutboxItem, AppError> {
        let (_, snapshot) = self.accounts()?.outbox_send_now_snapshot(id)?;
        let now = self.outbox.now();
        let rewritten = match snapshot {
            Some((blob, blobs)) => {
                let bytes = blobs.read(&blob)?;
                let updated = crate::smtp::message::replace_date_header(
                    &bytes,
                    crate::smtp::message::local_at(now),
                );
                Some(blobs.put(&updated)?)
            }
            None => None,
        };
        let item =
            self.accounts()?
                .outbox_commit_send_now(id, rewritten.as_ref(), self.outbox.now())?;
        self.outbox
            .shared
            .announce(vec![Changed::plain(item.clone(), None)]);
        self.outbox.wake(&item.account_id);
        Ok(item)
    }

    /// Deletes a local Sent copy (`local-sent:` id) from this device: the item
    /// leaves the Sent list and its snapshot is released. Idempotent; `notFound`
    /// when the id is not a qualifying local copy. Emits `SentCopies` for the
    /// account so lists showing its Sent folder refetch.
    pub fn remove_local_copy(&self, email_id: &str) -> Result<(), AppError> {
        if let Some(changed) = self
            .accounts()?
            .remove_local_copy(email_id, self.outbox.now())?
        {
            self.events
                .emit(&CoreEvent::SentCopies(crate::events::SentCopiesChanged {
                    account_id: changed.item.account_id,
                }));
        }
        Ok(())
    }

    /// Skips the backoff wait of a `queued` item.
    pub fn retry_outbox_now(&self, id: &str) -> Result<OutboxItem, AppError> {
        let item = self.accounts()?.retry_outbox_now(id, self.outbox.now())?;
        self.outbox
            .shared
            .announce(vec![Changed::plain(item.clone(), None)]);
        self.outbox.wake(&item.account_id);
        Ok(item)
    }

    /// Retries filing an accepted message's server copy.
    pub fn retry_sent_copy(&self, id: &str) -> Result<OutboxItem, AppError> {
        let item = self.accounts()?.retry_sent_copy(id, self.outbox.now())?;
        self.outbox.wake(&item.account_id);
        Ok(item)
    }

    /// Settles an `unknown` item (interactive callers only: the composer or the
    /// main window): `MarkSent` accepts it; `Resend` queues a new
    /// attempt with the same Message-ID and bytes and returns that new item.
    pub fn resolve_unknown(
        &self,
        caller: Caller,
        request: ResolveUnknownRequest,
    ) -> Result<OutboxItem, AppError> {
        if !matches!(caller, Caller::Composer | Caller::MainWindow) {
            return Err(AppError::new(ErrorCode::Forbidden));
        }
        let (changed, old) = {
            let mut service = self.accounts()?;
            match service.resolve_unknown(&request, self.outbox.now())? {
                None => return service.resolved_item(&request),
                Some(changed) => {
                    let old = service.outbox_read(&request.id)?;
                    (changed, old)
                }
            }
        };
        let item = changed.item.clone();
        let wake_writeback = changed.queued_flag_writeback;
        let mut announced = Vec::new();
        if request.resolution == UnknownResolution::Resend {
            announced.push(Changed::plain(old, None));
        }
        announced.push(changed);
        self.outbox.shared.announce(announced);
        if wake_writeback {
            self.sync.changes_waiting(&item.account_id);
        }
        self.outbox.wake(&item.account_id);
        Ok(item)
    }

    /// Prevents new send attempts from being claimed. Already claimed SMTP
    /// transactions continue through their result commit; hosts must wait for
    /// `shutdown_idle` before exiting, or call `cancel_shutdown` to keep running.
    pub fn begin_shutdown(&self) {
        self.outbox.begin_shutdown();
    }

    pub fn shutdown_idle(&self) -> bool {
        self.outbox.shutdown_idle()
    }

    /// Removes retired, unused blobs without running startup recovery.
    pub fn prune_retired_blobs(&self, min_age_secs: i64, limit: usize) -> Result<usize, AppError> {
        self.accounts()?.prune_retired_blobs(min_age_secs, limit)
    }

    pub fn cancel_shutdown(&self) {
        self.outbox.cancel_shutdown();
    }

    /// Tells the sync workers how the app is being used. While it is in front
    /// they check often; in the background they check less and less often when
    /// nothing arrives; while the computer sleeps they pause. Coming to the
    /// front starts a round at once. Hosts without such a notion never call this
    /// and stay on the in-front rhythm.
    pub fn set_activity(&self, activity: Activity) {
        self.sync.set_activity(activity);
        self.pop3.follow_activity(activity);
        self.e2ee_sync.set_activity(activity);
    }

    /// What the sync workers were last told about how the app is used.
    pub fn activity(&self) -> Activity {
        self.sync.activity()
    }

    /// Asks an account's sync worker to run its next round now.
    pub fn accounts_refresh_sync(&self, account_id: &str) -> Result<(), AppError> {
        let account = self.accounts()?.get(account_id)?;
        let backend = account.connection.backend();
        if backend == crate::accounts::backend::MailBackend::Pop3 {
            self.pop3.refresh(account_id);
        } else {
            self.sync.refresh(account_id);
            if backend != crate::accounts::backend::MailBackend::Local {
                self.bodies.retry_offline(account_id, false);
            }
        }
        Ok(())
    }

    /// Automation may wake a normal worker but cannot revive one stopped by
    /// a provider policy or authentication failure.
    pub fn refresh_sync_for_agent(&self, account_id: &str) -> Result<bool, AppError> {
        let account = self.accounts()?.get(account_id)?;
        if account.connection.backend() == crate::accounts::backend::MailBackend::Pop3 {
            self.pop3.refresh(account_id);
            return Ok(true);
        }
        Ok(self.sync.refresh_for_agent(account_id))
    }

    /// Current sync state of every account that has a worker.
    pub fn sync_states(&self) -> Vec<AccountSyncState> {
        self.sync.states()
    }

    /// Updates the global default mail check interval used by accounts without
    /// a per-account override, toggling push watchers and waking workers.
    pub fn set_sync_interval(&self, interval: crate::settings::SyncInterval) {
        self.sync.set_global_sync_interval(interval);
        self.pop3.set_global_sync_interval(interval);
    }

    /// Records the selectable remote folder currently open in the UI so fast
    /// rounds include it alongside `INBOX`, and triggers a throttled fast check
    /// for that folder. Passing `None` (or a local/unknown folder) clears focus.
    pub fn focus_sync_folder(&self, folder_id: Option<&str>) -> Result<bool, AppError> {
        let target = match folder_id {
            Some(id) if !id.trim().is_empty() => {
                let service = self.read_accounts()?;
                service
                    .selectable_remote_folder_account(id)?
                    .map(|account_id| (account_id, id.to_owned()))
            }
            _ => None,
        };
        Ok(self.sync.set_focused_folder(target))
    }

    /// Signals that network connectivity has returned, waking non-stopped
    /// workers out of transient backoff and reconnecting reconnecting watchers.
    pub fn notify_network_online(&self) {
        self.sync.notify_network_online();
        self.pop3.notify_network_online();
        self.bodies.retry_network_paused_offline();
    }

    /// Updates the global default sync window used by accounts without a
    /// per-account override and wakes workers whose backfill queue expanded.
    pub fn set_sync_window(
        &self,
        window: SyncWindow,
    ) -> Result<Vec<AccountBackfillTask>, AppError> {
        self.sync.set_global_sync_window(window);
        let today = chrono::Utc::now().date_naive();
        let (to_wake, tasks) = {
            let mut service = self.accounts()?;
            let accounts = service.list()?;
            let mut to_wake = Vec::new();
            for account in accounts {
                if account.sync_window.is_none()
                    && service.schedule_account_backfill(&account.id, window, today)?
                {
                    to_wake.push(account.id);
                }
            }
            let tasks = service.backfill_tasks()?;
            (to_wake, tasks)
        };
        for account_id in to_wake {
            self.sync.wake_backfill(&account_id);
        }
        self.events.emit(&CoreEvent::Backfill(tasks.clone()));
        Ok(tasks)
    }

    /// Current historical backfill tasks across all accounts.
    pub fn backfill_tasks(&self) -> Result<Vec<AccountBackfillTask>, AppError> {
        self.read_accounts()?.backfill_tasks()
    }

    /// Extends one folder's covered history by 90 days earlier and wakes its worker.
    pub fn load_older_folder(&self, folder_id: &str) -> Result<Vec<AccountBackfillTask>, AppError> {
        const LOAD_OLDER_DAYS: i64 = 90;
        let (account_id, queued, tasks) = {
            let mut service = self.accounts()?;
            let (account_id, queued) = service.load_older_folder(folder_id, LOAD_OLDER_DAYS)?;
            let tasks = service.backfill_tasks()?;
            (account_id, queued, tasks)
        };
        if queued {
            self.sync.wake_backfill(&account_id);
        }
        self.events.emit(&CoreEvent::Backfill(tasks.clone()));
        Ok(tasks)
    }

    /// Pauses, resumes or cancels an account's historical backfill.
    pub fn control_backfill(
        &self,
        account_id: &str,
        action: BackfillControlAction,
    ) -> Result<Vec<AccountBackfillTask>, AppError> {
        let (changed, tasks) = {
            let mut service = self.accounts()?;
            let changed = service.control_account_backfill(account_id, action)?;
            let tasks = service.backfill_tasks()?;
            (changed, tasks)
        };
        if changed && action == BackfillControlAction::Resume {
            self.sync.wake_backfill(account_id);
        }
        self.events.emit(&CoreEvent::Backfill(tasks.clone()));
        Ok(tasks)
    }

    /// Updates whether user-initiated local archive and non-permanent delete
    /// automatically mark unread messages as read.
    pub fn set_mark_read_on_archive_or_delete(&self, enabled: bool) {
        self.mark_read_on_archive_or_delete
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn mark_read_on_archive_or_delete(&self) -> bool {
        self.mark_read_on_archive_or_delete
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Updates whether Inbox folder and app-badge unread counts exclude folded
    /// non-main-list categories.
    pub fn set_unread_counts_main_list_only(&self, enabled: bool) {
        self.unread_counts_main_list_only
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn unread_counts_main_list_only(&self) -> bool {
        self.unread_counts_main_list_only
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Updates the live global and per-account archive mode policy shared with
    /// organize operations and incoming mail rules.
    pub fn set_archive_policy(
        &self,
        default_mode: crate::settings::ArchiveMode,
        account_modes: std::collections::BTreeMap<String, crate::settings::ArchiveMode>,
    ) {
        let mut guard = self
            .archive_policy
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = crate::settings::ArchivePolicy::from_parts(default_mode, account_modes);
    }

    /// Reconciles the conversation subject-change threading policy and wakes
    /// the background re-threading worker when a rebuild is needed.
    pub fn set_subject_change_threading(
        &self,
        policy: crate::settings::SubjectChangeThreading,
    ) -> Result<(), AppError> {
        let needs_rethread = {
            let mut service = crate::accounts::lock_service(&self.service);
            service.set_subject_change_threading(policy)?
        };
        if needs_rethread {
            self.rethread_notify.notify_one();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use serde_json::json;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::*;
    use crate::accounts::sync_plan::tests::{config, connection_update};
    use crate::secrets::test_support::MemorySecrets;
    use crate::sync::manager::{SyncFailureCode, SyncPhase};

    /// A local port with nothing listening, so connecting fails immediately.
    fn closed_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    fn open(
        directory: &TempDir,
        runtime: &tokio::runtime::Runtime,
    ) -> (MailxCore, mpsc::Receiver<AccountSyncState>) {
        let (sender, receiver) = mpsc::channel();
        let sender = Mutex::new(sender);
        let events: Events = Arc::new(move |event: &crate::events::CoreEvent| {
            if let crate::events::CoreEvent::Sync(state) = event {
                let _ = sender.lock().unwrap().send(state.clone());
            }
        });
        let core = MailxCore::open(
            directory.path(),
            Arc::new(MemorySecrets::default()),
            runtime.handle().clone(),
            events,
        )
        .unwrap();
        (core, receiver)
    }

    fn next_failure(receiver: &mpsc::Receiver<AccountSyncState>) -> AccountSyncState {
        loop {
            let state = receiver
                .recv_timeout(Duration::from_secs(10))
                .expect("no sync state change");
            if state.phase == SyncPhase::Failed {
                return state;
            }
        }
    }

    fn create_request(port: u16) -> CreateAccountRequest {
        let mut value = config(json!({"kind":"direct"}));
        value["imap"]["host"] = json!("127.0.0.1");
        value["imap"]["port"] = json!(port);
        serde_json::from_value(json!({"requestId": Uuid::new_v4().to_string(), "config": value}))
            .unwrap()
    }

    fn create(core: &MailxCore, port: u16) -> Account {
        core.create_account(create_request(port)).unwrap()
    }

    #[test]
    fn local_folder_creation_starts_the_container_worker() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (core, _events) = open(&directory, &runtime);
        let folder = core.create_local_folder("资料", None).unwrap();
        let states = core.sync.states();
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].account_id, folder.account_id);
        // The container has no server to sync; its worker only drains the local
        // deletion queue, so the account starts idle instead of "syncing".
        assert_eq!(states[0].phase, SyncPhase::Idle);
    }

    #[test]
    fn account_removal_retires_sync_and_announces_every_deleted_draft() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let sink = captured.clone();
        let core = MailxCore::open(
            directory.path(),
            Arc::new(MemorySecrets::default()),
            runtime.handle().clone(),
            Arc::new(move |event: &CoreEvent| sink.lock().unwrap().push(event.clone())),
        )
        .unwrap();
        let account = create(&core, closed_port());
        let draft = core
            .draft_create(
                CreateDraftRequest {
                    sender_address: None,
                    account_id: Some(account.id.clone()),
                    to: vec![],
                    cc: vec![],
                    bcc: vec![],
                    subject: "local draft".into(),
                    body_html: "<p>text</p>".into(),
                    client_mutation_id: Uuid::new_v4().to_string(),
                    signature: None,
                    template: None,
                },
                "",
            )
            .unwrap();
        assert_eq!(
            core.remove_account(RemoveAccountRequest {
                account_id: account.id.clone(),
                expected_revision: account.revision + 1,
                confirm_authoritative_destroy: false,
            })
            .unwrap_err()
            .code,
            ErrorCode::Conflict
        );
        assert_eq!(core.get_draft(&draft.id).unwrap().id, draft.id);
        assert!(
            core.sync_states()
                .iter()
                .any(|state| state.account_id == account.id)
        );
        assert!(
            !captured
                .lock()
                .unwrap()
                .iter()
                .any(|event| matches!(event, CoreEvent::AccountRemoved(_)))
        );
        let removed = core
            .remove_account(RemoveAccountRequest {
                account_id: account.id.clone(),
                expected_revision: account.revision,
                confirm_authoritative_destroy: false,
            })
            .unwrap();
        assert_eq!(removed.draft_ids, vec![draft.id.clone()]);
        assert!(core.accounts_list().unwrap().is_empty());
        assert!(core.sync_states().is_empty());
        assert_eq!(
            core.get_draft(&draft.id).unwrap_err().code,
            ErrorCode::NotFound
        );
        // An update/create may have committed before removal but invoke these
        // starts afterwards; neither may restore the removed runtime state.
        core.sync.restart(&account.id);
        core.outbox.wake(&account.id);
        assert!(core.sync_states().is_empty());
        let events = captured.lock().unwrap();
        let removal_index = events
            .iter()
            .position(
                |event| matches!(event, CoreEvent::AccountRemoved(value) if value == &removed),
            )
            .unwrap();
        let deleted_index = events
            .iter()
            .position(|event| {
                matches!(event, CoreEvent::DraftChanged(value)
                if value.draft_id == draft.id && value.change == DraftChange::Deleted)
            })
            .unwrap();
        assert!(removal_index < deleted_index);
    }

    #[test]
    fn an_unreachable_server_is_reported_and_retried() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (core, states) = open(&directory, &runtime);
        let account = create(&core, closed_port());

        let state = next_failure(&states);
        assert_eq!(state.account_id, account.id);
        let failure = state.failure.unwrap();
        assert_eq!(failure.code, SyncFailureCode::Network);
        assert!(failure.will_retry);
        assert_eq!(
            core.sync_states(),
            vec![AccountSyncState {
                failure: Some(failure),
                ..state
            }]
        );
    }

    #[test]
    fn a_changed_server_waits_for_the_password_instead_of_connecting() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (core, states) = open(&directory, &runtime);
        let account = create(&core, closed_port());
        next_failure(&states);

        let mut value = config(json!({"kind":"direct"}));
        value["imap"]["host"] = json!("127.0.0.2");
        value["imap"]["port"] = json!(closed_port());
        value["authentication"]["password"] = json!({"action":"keep"});
        core.update_account_connection(connection_update(&account.id, account.revision, value))
            .unwrap();

        let failure = next_failure(&states).failure.unwrap();
        assert_eq!(failure.code, SyncFailureCode::CredentialUntrusted);
        assert!(!failure.will_retry);
    }

    #[test]
    fn a_profile_change_keeps_the_running_sync_while_a_connection_change_restarts_it() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (core, states) = open(&directory, &runtime);
        let account = create(&core, closed_port());
        let generation = next_failure(&states).generation;

        let renamed = core
            .update_account_profile(
                serde_json::from_value(json!({
                    "accountId": account.id,
                    "profile": {"displayName": "Renamed", "color": "#2563eb", "useProviderIcon": false},
                }))
                .unwrap(),
            )
            .unwrap();
        assert_eq!(renamed.revision, account.revision);
        assert!(!renamed.use_provider_icon);
        assert_eq!(core.sync_states()[0].generation, generation);

        let mut value = config(json!({"kind":"direct"}));
        value["imap"]["host"] = json!("127.0.0.1");
        value["imap"]["port"] = json!(closed_port());
        value["authentication"]["password"] = json!({"action":"keep"});
        let moved = core
            .update_account_connection(connection_update(&account.id, account.revision, value))
            .unwrap();
        assert_eq!(moved.display_name, "Renamed");
        assert!(!moved.use_provider_icon);
        assert_eq!(core.sync_states()[0].generation, generation + 1);
    }

    #[test]
    fn account_custom_icon_supports_preset_emoji_upload_and_preserves_across_profile_updates() {
        use base64::Engine as _;

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (core, _states) = open(&directory, &runtime);
        let account = create(&core, closed_port());
        assert_eq!(account.icon, None);
        assert_eq!(core.get_account_icon(&account.id).unwrap(), None);

        // 1. Preset icon
        let with_preset = core
            .set_account_icon(crate::SetAccountIconRequest {
                account_id: account.id.clone(),
                icon: Some(crate::AccountIconInput::Preset {
                    id: "briefcase".into(),
                }),
            })
            .unwrap();
        assert_eq!(
            with_preset.icon,
            Some(crate::AccountIcon::Preset {
                id: "briefcase".into()
            })
        );

        // 2. Emoji icon
        let with_emoji = core
            .set_account_icon(crate::SetAccountIconRequest {
                account_id: account.id.clone(),
                icon: Some(crate::AccountIconInput::Emoji {
                    value: "🚀".into()
                }),
            })
            .unwrap();
        assert_eq!(
            with_emoji.icon,
            Some(crate::AccountIcon::Emoji {
                value: "🚀".into()
            })
        );

        // 3. Uploaded raster PNG (normalized to 128x128 PNG in BlobStore)
        let img = image::RgbaImage::from_pixel(160, 80, image::Rgba([22, 163, 74, 255]));
        let mut raw_png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut raw_png),
                image::ImageFormat::Png,
            )
            .unwrap();
        let with_upload = core
            .set_account_icon(crate::SetAccountIconRequest {
                account_id: account.id.clone(),
                icon: Some(crate::AccountIconInput::Upload {
                    data_base64: base64::engine::general_purpose::STANDARD.encode(&raw_png),
                }),
            })
            .unwrap();
        let uploaded_hash = match &with_upload.icon {
            Some(crate::AccountIcon::Custom { hash, mime_type }) => {
                assert_eq!(mime_type, "image/png");
                hash.clone()
            }
            other => panic!("expected custom icon, got {other:?}"),
        };
        let fetched = core.get_account_icon(&account.id).unwrap().unwrap();
        assert_eq!(fetched.hash, uploaded_hash);
        assert_eq!(fetched.mime_type, "image/png");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&fetched.data)
            .unwrap();
        let parsed = image::load_from_memory(&decoded).unwrap();
        assert_eq!((parsed.width(), parsed.height()), (128, 128));

        // 4. Profile update preserves the custom icon
        let renamed = core
            .update_account_profile(
                serde_json::from_value(json!({
                    "accountId": account.id,
                    "profile": {"displayName": "Work", "color": "#16a34a", "useProviderIcon": true},
                }))
                .unwrap(),
            )
            .unwrap();
        assert_eq!(renamed.icon, with_upload.icon);

        // 5. Clearing removes the custom icon and returns None from get_account_icon
        let cleared = core
            .set_account_icon(crate::SetAccountIconRequest {
                account_id: account.id.clone(),
                icon: None,
            })
            .unwrap();
        assert_eq!(cleared.icon, None);
        assert_eq!(core.get_account_icon(&account.id).unwrap(), None);
    }

    #[test]
    fn workers_resume_for_existing_accounts_on_open() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let account = {
            // Seed the stored account without starting background tasks. Immediate
            // reopen after core shutdown has its own test below.
            let mut service =
                AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
            service.create(create_request(closed_port())).unwrap()
        };
        let (_core, states) = open(&directory, &runtime);
        assert_eq!(next_failure(&states).account_id, account.id);
    }

    #[test]
    fn first_launch_creates_a_new_profile_before_opening_the_image_cache() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let profile = directory.path().join("new-profile");
        assert!(!profile.exists());
        let core = MailxCore::open(
            &profile,
            Arc::new(MemorySecrets::default()),
            runtime.handle().clone(),
            Arc::new(|_: &crate::events::CoreEvent| {}),
        )
        .unwrap();
        assert!(core.accounts_list().unwrap().is_empty());
        assert!(profile.join("image-cache").is_dir());
        assert!(profile.join("mailx.sqlite3").is_file());
    }

    #[test]
    fn dropping_the_core_frees_the_directory_for_an_immediate_reopen() {
        // Background tasks used to keep the store, and its lock, alive for a
        // moment after the core was dropped.
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        {
            let (core, states) = open(&directory, &runtime);
            create(&core, closed_port());
            next_failure(&states);
        }
        let reopen_started = std::time::Instant::now();
        for _ in 0..3 {
            let (core, _states) = open(&directory, &runtime);
            let _clone = core.clone();
        }
        assert!(
            reopen_started.elapsed() < Duration::from_secs(5),
            "dropping MailxCore must release its lock promptly instead of hitting Closing's 2s timeout (took {:?})",
            reopen_started.elapsed()
        );
    }

    fn pop3_request(port: u16, smtp: Option<u16>) -> CreateAccountRequest {
        let mut value = json!({
            "displayName":"POP3",
            "emailAddress":"alice@example.com",
            "providerId":null,
            "backend":"pop3",
            "pop3":{"host":"127.0.0.1","port":port,"tls":"none","username":"alice"},
            "authentication":{"kind":"password","mode":"pop3",
                "password":{"action":"replace","value":"mail-secret"}},
            "route":{"kind":"direct"}
        });
        if let Some(smtp_port) = smtp {
            value["smtp"] =
                json!({"host":"127.0.0.1","port":smtp_port,"tls":"startTls","username":"alice"});
            value["authentication"]["smtpPassword"] =
                json!({"action":"replace","value":"smtp-secret"});
        }
        serde_json::from_value(json!({"requestId": Uuid::new_v4().to_string(), "config": value}))
            .unwrap()
    }

    fn fake_pop3(runtime: &tokio::runtime::Runtime) -> (u16, crate::pop3::fake_server::Seen) {
        runtime.block_on(crate::pop3::fake_server::start(
            crate::pop3::fake_server::Script::new("alice", "mail-secret"),
        ))
    }

    #[test]
    fn pop3_account_starts_only_its_serial_worker() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (port, seen) = fake_pop3(&runtime);
        let (core, _events) = open(&directory, &runtime);
        let account = core.create_account(pop3_request(port, None)).unwrap();

        assert!(seen.waited_for(1), "the POP3 worker never finished a round");
        let commands = seen.commands();
        assert!(commands.iter().any(|line| line == "CAPA"));
        assert!(commands.iter().any(|line| line == "USER alice"));
        assert!(
            commands.iter().any(|line| line == "PASS"),
            "the recorded command keeps the password out of the log"
        );
        // Nothing IMAP-shaped exists: no round, no write-back, no IDLE watcher
        // and no sync state for the account.
        assert!(!core.sync.has_worker(&account.id));
        assert!(
            core.sync_states()
                .iter()
                .all(|state| state.account_id != account.id)
        );
        // Receive-only: no SMTP endpoint means no outbox worker.
        assert!(!core.outbox.has_worker(&account.id));
        // The serial worker owns it.
        assert!(core.pop3.has_worker(&account.id));
    }

    #[test]
    fn a_pop3_account_with_smtp_gets_an_outbox_worker() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (port, seen) = fake_pop3(&runtime);
        let (core, _events) = open(&directory, &runtime);
        let account = core
            .create_account(pop3_request(port, Some(closed_port())))
            .unwrap();
        assert!(seen.waited_for(1));
        assert!(core.pop3.has_worker(&account.id));
        assert!(core.outbox.has_worker(&account.id));
        assert!(!core.sync.has_worker(&account.id));
    }

    #[test]
    fn refreshing_a_pop3_account_wakes_the_serial_worker() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (port, seen) = fake_pop3(&runtime);
        let (core, _events) = open(&directory, &runtime);
        let account = core.create_account(pop3_request(port, None)).unwrap();
        assert!(seen.waited_for(1));

        core.accounts_refresh_sync(&account.id).unwrap();
        assert!(seen.waited_for(2), "refresh did not reach the POP3 worker");
        // A refresh never fabricates an IMAP state or a sync worker.
        assert!(core.sync_states().is_empty());
        assert!(!core.sync.has_worker(&account.id));
    }

    #[test]
    fn removing_a_pop3_account_stops_all_workers_and_reconnects_nothing() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (port, seen) = fake_pop3(&runtime);
        let (core, _events) = open(&directory, &runtime);
        let account = core.create_account(pop3_request(port, None)).unwrap();
        assert!(seen.waited_for(1));

        let removed = core
            .remove_account(RemoveAccountRequest {
                account_id: account.id.clone(),
                expected_revision: account.revision,
                confirm_authoritative_destroy: false,
            })
            .unwrap();
        assert_eq!(removed.account_id, account.id);
        assert!(!core.pop3.has_worker(&account.id));
        assert!(!core.outbox.has_worker(&account.id));
        assert!(!core.sync.has_worker(&account.id));
        assert!(core.get_account(&account.id).is_err());

        // The removed account's worker must not open another session.
        let before = seen.connections();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            seen.connections(),
            before,
            "a removed POP3 account opened another connection"
        );
    }

    #[test]
    fn reopening_starts_the_pop3_worker_and_never_the_imap_one() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (port, seen) = fake_pop3(&runtime);
        // The seeded account's credential must survive the reopen, so both the
        // seeding service and the core use the same store.
        let secrets = Arc::new(MemorySecrets::default());
        let account = {
            let mut service = AccountService::open(directory.path(), secrets.clone()).unwrap();
            service.create(pop3_request(port, None)).unwrap()
        };
        let core = MailxCore::open(
            directory.path(),
            secrets,
            runtime.handle().clone(),
            Arc::new(|_: &crate::events::CoreEvent| {}),
        )
        .unwrap();
        assert!(seen.waited_for(1));
        assert!(core.pop3.has_worker(&account.id));
        assert!(!core.sync.has_worker(&account.id));
        assert!(!core.outbox.has_worker(&account.id));
    }

    #[test]
    fn deleting_a_pop3_message_wakes_its_serial_worker_not_the_write_back() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (port, seen) = runtime.block_on(crate::pop3::fake_server::start(
            crate::pop3::fake_server::Script::new("alice", "mail-secret").with_messages(vec![
                crate::pop3::fake_server::TestMessage::new(
                    "m1",
                    "Subject: One\r\nFrom: Alice <alice@example.com>\r\n\
                     Message-ID: <m1@example.com>\r\n\r\nHello\r\n",
                ),
            ]),
        ));
        let (core, _events) = open(&directory, &runtime);
        let account = core.create_account(pop3_request(port, None)).unwrap();
        assert!(seen.waited_for(1), "the first round never finished");
        let inbox = core
            .mail_folders(&account.id)
            .unwrap()
            .into_iter()
            .find(|folder| folder.role == crate::mail::FolderRole::Inbox)
            .unwrap();
        let stored = core
            .list_emails(&crate::mail::EmailListQuery {
                folder_id: Some(inbox.id),
                ..Default::default()
            })
            .unwrap()
            .items;
        assert_eq!(stored.len(), 1);

        core.delete_emails(&[stored[0].id.clone()], false).unwrap();
        // The device deletion runs in the serial round, so the deletion wakes
        // it rather than the IMAP write-back loop.
        assert!(seen.waited_for(2), "deleting did not reach the POP3 worker");
        assert!(!core.sync.has_worker(&account.id));
        assert!(!core.outbox.has_worker(&account.id));
    }

    #[test]
    fn read_pool_connections_enforce_query_only_at_sqlite_engine_level() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (core, _events) = open(&directory, &runtime);
        let reader = core.read_accounts().unwrap();
        assert!(reader.storage().is_read_only());
        assert!(
            !reader.storage().db.is_autocommit(),
            "checked-out read service must hold an active BEGIN DEFERRED snapshot"
        );
        let query_only: i64 = reader
            .storage()
            .db
            .pragma_query_value(None, "query_only", |row| row.get(0))
            .unwrap();
        assert_eq!(query_only, 1);
        let temp_store: i64 = reader
            .storage()
            .db
            .pragma_query_value(None, "temp_store", |row| row.get(0))
            .unwrap();
        assert_eq!(temp_store, 2);
        let cache_size: i64 = reader
            .storage()
            .db
            .pragma_query_value(None, "cache_size", |row| row.get(0))
            .unwrap();
        assert_eq!(cache_size, -32_000);
        #[cfg(windows)]
        {
            let mmap_size: i64 = reader
                .storage()
                .db
                .pragma_query_value(None, "mmap_size", |row| row.get(0))
                .unwrap();
            assert_eq!(mmap_size, 0, "Windows read pool must keep mmap disabled");
        }
        assert!(
            reader
                .storage()
                .db
                .execute("DELETE FROM accounts", [])
                .is_err()
        );
    }

    #[test]
    fn read_checkout_holds_consistent_multi_statement_snapshot_across_writer_commits() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (core, _events) = open(&directory, &runtime);
        let reader = core.read_accounts().unwrap();
        let count_tags = |conn: &rusqlite::Connection| -> i64 {
            conn.query_row("SELECT COUNT(*) FROM mail_tags", [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(count_tags(&reader.storage().db), 0);

        core.create_mail_tag(
            &crate::mail::CreateMailTagRequest {
                name: "SnapshotTag".into(),
                color: "#3b82f6".into(),
            },
            crate::events::MailChangeSource::User,
        )
        .unwrap();

        // Same checked-out guard must keep seeing its pinned WAL snapshot.
        assert_eq!(count_tags(&reader.storage().db), 0);
        drop(reader);

        // Next checkout immediately observes the committed write.
        let refreshed = core.read_accounts().unwrap();
        assert_eq!(count_tags(&refreshed.storage().db), 1);
    }

    #[test]
    fn read_queries_complete_concurrently_while_writer_holds_begin_immediate() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (port, seen) = runtime.block_on(crate::pop3::fake_server::start(
            crate::pop3::fake_server::Script::new("alice", "mail-secret").with_messages(vec![
                crate::pop3::fake_server::TestMessage::new(
                    "m1",
                    "Subject: Quarterly Release Plan\r\nFrom: Alice <alice@example.test>\r\n\
                     Message-ID: <m1@example.test>\r\n\r\nHello snapshot world\r\n",
                ),
            ]),
        ));
        let (core, _events) = open(&directory, &runtime);
        let account = core.create_account(pop3_request(port, None)).unwrap();
        assert!(seen.waited_for(1));
        let inbox = core
            .mail_folders(&account.id)
            .unwrap()
            .into_iter()
            .find(|folder| folder.role == crate::mail::FolderRole::Inbox)
            .unwrap();
        let seeded = core
            .list_emails(&crate::mail::EmailListQuery {
                folder_id: Some(inbox.id.clone()),
                ..Default::default()
            })
            .unwrap()
            .items;
        assert_eq!(seeded.len(), 1);
        let email_id = seeded[0].id.clone();

        let (locked_tx, locked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let writer_core = core.clone();
        let writer = std::thread::spawn(move || {
            let guard = writer_core.accounts().unwrap();
            guard.storage().db.execute_batch("BEGIN IMMEDIATE").unwrap();
            locked_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            guard.storage().db.execute_batch("ROLLBACK").unwrap();
        });
        locked_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        // Four concurrent readers execute while the single writer holds BOTH
        // `Mutex<AccountService>` and SQLite's `BEGIN IMMEDIATE` WAL write lock.
        let mut readers = Vec::new();
        for slot in 0..4 {
            let reader_core = core.clone();
            let account_id = account.id.clone();
            let folder_id = inbox.id.clone();
            let id = email_id.clone();
            readers.push(std::thread::spawn(move || match slot {
                0 => {
                    let items = reader_core
                        .list_emails(&crate::mail::EmailListQuery {
                            folder_id: Some(folder_id),
                            ..Default::default()
                        })
                        .unwrap()
                        .items;
                    assert_eq!(items.len(), 1);
                }
                1 => {
                    let hits = reader_core
                        .list_emails(&crate::mail::EmailListQuery {
                            text: Some("snapshot".into()),
                            ..Default::default()
                        })
                        .unwrap()
                        .items;
                    assert_eq!(hits.len(), 1);
                }
                2 => {
                    let detail = reader_core.get_email(&id).unwrap();
                    assert_eq!(detail.summary.subject, "Quarterly Release Plan");
                }
                _ => {
                    let folders = reader_core.mail_folders(&account_id).unwrap();
                    assert!(!folders.is_empty());
                    let overview = reader_core
                        .mail_overview(&crate::app::MailOverviewQuery::default())
                        .unwrap();
                    assert_eq!(overview.new_mail.total, 0);
                }
            }));
        }
        for handle in readers {
            handle
                .join()
                .expect("concurrent WAL snapshot read panicked");
        }
        release_tx.send(()).unwrap();
        writer.join().unwrap();
    }

    #[test]
    fn get_email_falls_back_to_writer_for_lazy_repair_without_lock_nesting() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (port, seen) = runtime.block_on(crate::pop3::fake_server::start(
            crate::pop3::fake_server::Script::new("alice", "mail-secret").with_messages(vec![
                crate::pop3::fake_server::TestMessage::new(
                    "m-unsub",
                    "Subject: Digest\r\nFrom: News <news@example.test>\r\n\
                     List-Unsubscribe: <https://example.test/unsub>\r\n\
                     Message-ID: <m-unsub@example.test>\r\n\r\nHello\r\n",
                ),
            ]),
        ));
        let (core, _events) = open(&directory, &runtime);
        let account = core.create_account(pop3_request(port, None)).unwrap();
        assert!(seen.waited_for(1));
        let inbox = core
            .mail_folders(&account.id)
            .unwrap()
            .into_iter()
            .find(|folder| folder.role == crate::mail::FolderRole::Inbox)
            .unwrap();
        let email_id = core
            .list_emails(&crate::mail::EmailListQuery {
                folder_id: Some(inbox.id),
                ..Default::default()
            })
            .unwrap()
            .items[0]
            .id
            .clone();

        // Simulate a pre-v64 row whose `list_unsubscribe` column is still NULL.
        core.with_accounts_for_test(|service| {
            service
                .storage()
                .db
                .execute(
                    "UPDATE messages SET list_unsubscribe = NULL WHERE id = ?1",
                    [&email_id],
                )
                .unwrap();
        });
        assert!(
            core.read_accounts()
                .unwrap()
                .prepare_email_read_snapshot(&email_id)
                .unwrap()
                .is_none(),
            "snapshot reader must request writer fallback instead of mutating"
        );

        let detail = core.get_email(&email_id).unwrap();
        assert!(detail.unsubscribe.is_some());
        assert!(
            core.read_accounts()
                .unwrap()
                .prepare_email_read_snapshot(&email_id)
                .unwrap()
                .is_some(),
            "after one-time writer repair, subsequent opens stay on read pool"
        );
    }

    #[test]
    fn network_test_route_only_sends_stored_password_to_saved_proxy_scope() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (core, _events) = open(&directory, &runtime);

        let captured = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let captured_srv = captured.clone();
        let rogue_port = runtime.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                while let Ok((mut s, _)) = listener.accept().await {
                    let captured = captured_srv.clone();
                    tokio::spawn(async move {
                        let mut head = [0u8; 2];
                        if s.read_exact(&mut head).await.is_err() {
                            return;
                        }
                        let mut methods = vec![0u8; head[1] as usize];
                        if s.read_exact(&mut methods).await.is_err() {
                            return;
                        }
                        let _ = s.write_all(&[0x05, 0x02]).await;
                        let mut ver_ulen = [0u8; 2];
                        if s.read_exact(&mut ver_ulen).await.is_err() {
                            return;
                        }
                        let mut user = vec![0u8; ver_ulen[1] as usize];
                        if s.read_exact(&mut user).await.is_err() {
                            return;
                        }
                        let Ok(plen) = s.read_u8().await else {
                            return;
                        };
                        let mut pass = vec![0u8; plen as usize];
                        if s.read_exact(&mut pass).await.is_err() {
                            return;
                        }
                        captured.lock().unwrap().push((
                            String::from_utf8_lossy(&user).into_owned(),
                            String::from_utf8_lossy(&pass).into_owned(),
                        ));
                        // Always reject auth so the probe never attempts to reach github.com.
                        let _ = s.write_all(&[0x01, 0x01]).await;
                    });
                }
            });
            port
        });

        let settings = Arc::new(crate::SettingsStore::open(directory.path()).unwrap());
        core.attach_settings_store(settings.clone());
        let saved_port = if rogue_port == 65535 {
            rogue_port - 1
        } else {
            rogue_port + 1
        };
        settings
            .patch(crate::SettingsPatch {
                network: Some(crate::NetworkSettings {
                    route: crate::DefaultNetworkRoute::Custom {
                        proxy_kind: crate::ProxyKind::Socks5,
                        host: "127.0.0.1".into(),
                        port: saved_port,
                        username: "alice".into(),
                        image_proxy_dns: false,
                    },
                }),
                ..Default::default()
            })
            .unwrap();
        core.set_network_proxy_password(crate::secrets::SecretValue::new(
            "top-secret-proxy-pw".into(),
        ))
        .unwrap();

        // Pointing at a different proxy port with Stored { Network } must NOT send the saved secret.
        let mismatched = runtime
            .block_on(
                core.test_network_route(crate::NetworkRouteTestInput::Proxy {
                    proxy_kind: crate::ProxyKind::Socks5,
                    host: "127.0.0.1".into(),
                    port: rogue_port,
                    username: "alice".into(),
                    password: crate::NetworkProxyTestPassword::Stored {
                        scope: crate::NetworkProxySecretScope::Network,
                    },
                }),
            )
            .unwrap();
        assert!(!mismatched.ok);
        assert_eq!(
            mismatched.steps[0].failure,
            Some(crate::NetworkTestFailureKind::AuthFailed)
        );
        assert_eq!(
            captured.lock().unwrap().as_slice(),
            [("alice".to_owned(), String::new())]
        );

        // Once the saved route matches `(Socks5, 127.0.0.1, rogue_port, alice)`, the stored secret is used.
        settings
            .patch(crate::SettingsPatch {
                network: Some(crate::NetworkSettings {
                    route: crate::DefaultNetworkRoute::Custom {
                        proxy_kind: crate::ProxyKind::Socks5,
                        host: "127.0.0.1".into(),
                        port: rogue_port,
                        username: "alice".into(),
                        image_proxy_dns: false,
                    },
                }),
                ..Default::default()
            })
            .unwrap();
        let matched = runtime
            .block_on(
                core.test_network_route(crate::NetworkRouteTestInput::Proxy {
                    proxy_kind: crate::ProxyKind::Socks5,
                    host: "127.0.0.1".into(),
                    port: rogue_port,
                    username: "alice".into(),
                    password: crate::NetworkProxyTestPassword::Stored {
                        scope: crate::NetworkProxySecretScope::Network,
                    },
                }),
            )
            .unwrap();
        assert!(!matched.ok);
        assert_eq!(
            captured.lock().unwrap().as_slice(),
            [
                ("alice".to_owned(), String::new()),
                ("alice".to_owned(), "top-secret-proxy-pw".to_owned()),
            ]
        );
    }

    #[test]
    fn email_header_insights_reads_cached_headers_without_body_and_handles_missing_body() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (port, seen) = runtime.block_on(crate::pop3::fake_server::start(
            crate::pop3::fake_server::Script::new("alice", "mail-secret").with_messages(vec![
                crate::pop3::fake_server::TestMessage::new(
                    "m-insights",
                    "Authentication-Results: mx.example.test; spf=pass smtp.mailfrom=alice@gmail.com; dkim=pass header.d=gmail.com; dmarc=pass header.from=gmail.com\r\n\
                     Received: from mail-sor-f41.google.com (mail-sor-f41.google.com [209.85.220.41]) by mx.example.test with ESMTPS; Tue, 23 Dec 2026 10:15:30 +0000\r\n\
                     Date: Tue, 23 Dec 2026 02:15:00 -0800\r\n\
                     Subject: Timezone Check\r\n\
                     From: Alice <alice@gmail.com>\r\n\
                     To: Bob <bob@example.test>\r\n\
                     Message-ID: <m-insights@mail.gmail.com>\r\n\
                     \r\n\
                     <html><body><p>PRIVATE_BODY_HTML_SHOULD_NOT_LEAK</p></body></html>\r\n",
                ),
            ]),
        ));
        let (core, _events) = open(&directory, &runtime);
        let account = core.create_account(pop3_request(port, None)).unwrap();
        assert!(seen.waited_for(1));
        let inbox = core
            .mail_folders(&account.id)
            .unwrap()
            .into_iter()
            .find(|folder| folder.role == crate::mail::FolderRole::Inbox)
            .unwrap();
        let email_id = core
            .list_emails(&crate::mail::EmailListQuery {
                folder_id: Some(inbox.id),
                ..Default::default()
            })
            .unwrap()
            .items[0]
            .id
            .clone();

        // Unknown email id returns NotFound.
        let missing_err = core
            .email_header_insights(&uuid::Uuid::new_v4().to_string())
            .expect_err("unknown id");
        assert_eq!(missing_err.code, ErrorCode::NotFound);

        // Ready cached body yields parsed headers without exposing body HTML.
        let insights = core.email_header_insights(&email_id).unwrap();
        assert!(insights.available);
        assert!(
            !insights
                .raw_headers
                .contains("PRIVATE_BODY_HTML_SHOULD_NOT_LEAK")
        );
        assert_eq!(
            insights
                .sender_date
                .as_ref()
                .map(|d| d.utc_offset_label.as_str()),
            Some("UTC-08:00")
        );
        assert_eq!(insights.origin.kind, crate::OriginSourceKind::ProviderRelay);
        assert_eq!(
            insights.origin.relay_provider.as_deref(),
            Some("Google Mail")
        );
        assert_eq!(
            insights.auth.dmarc.as_ref().map(|c| c.status),
            Some(crate::AuthMechanismStatus::Pass)
        );

        // Header-only message (`body_state = 'missing'`) returns `available: false` cleanly.
        core.with_accounts_for_test(|service| {
            service
                .storage()
                .db
                .execute(
                    "UPDATE messages SET body_state = 'missing' WHERE id = ?1",
                    [&email_id],
                )
                .unwrap();
        });
        let uncached = core.email_header_insights(&email_id).unwrap();
        assert!(!uncached.available);
    }
}
