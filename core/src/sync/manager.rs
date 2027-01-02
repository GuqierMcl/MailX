//! Per-account background workers for all selectable folder headers.
//!
//! Each account gets one task that owns its IMAP connections. Workers never
//! hold the account database lock across network I/O: they read a sync plan,
//! talk to the server unlocked, then store the result in a short transaction.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use ts_rs::TS;

use super::cadence::{Activity, Cadence, FRONT_WAKE_MIN_GAP, FULL_SWEEP_MIN_INTERVAL};
use super::diagnostics::{
    AnnouncedMail, PushDiagnostics, RoundDiagnostics, StoredMail, folder_alias, log_new_mail,
    token_backend,
};
use super::held::{self, HOLD_LIMIT, HeldSession};
use super::idle::{self, IdleControl, IdleHealth};
use super::sign_in::{SignInGate, SignInGates, with_jitter};
use super::{
    backfill::{self, BackfillTurn},
    folders, messages, writeback,
};
use crate::accounts::AccountService;
use crate::accounts::sync_plan::PlanError;
use crate::diagnostics::ImapLoginChannel;
use crate::error::{AppError, ErrorCode};
use crate::events::{CoreEvent, Events, NewMailMessage};
use crate::imap::{ImapError, Session};
use crate::net::NetError;
use crate::net::certificate::CertificateProblem;
use crate::settings::{SyncInterval, SyncWindow};

const FOLDER_REFRESH_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Per-folder cooldown for on-demand and focus folder sync requests so UI
/// refetches after a completed sync do not loop immediately.
const ON_DEMAND_FOLDER_COOLDOWN: Duration = Duration::from_secs(15);
/// Minimum interval between network-online recovery bursts across accounts.
const ONLINE_RECOVERY_COOLDOWN: Duration = Duration::from_secs(3);
/// Bounded retry attempts when IMAP refuses an OAuth login while the grant
/// itself is still valid (enough rounds to span multiple refresh cooldowns).
pub(super) const MAX_OAUTH_REJECTION_RETRIES: u32 = 8;
/// Bounded automatic retry rounds when a previously-synced account receives
/// `SyncFailureCode::Authentication` (2 retries = 3 total attempts, well below
/// typical 5–10 attempt account-lockout thresholds).
pub(super) const MAX_AUTH_REJECTION_RETRIES: u32 = 2;
const AUTH_RETRY_DELAYS: [Duration; MAX_AUTH_REJECTION_RETRIES as usize] =
    [Duration::from_secs(30), Duration::from_secs(120)];
/// Bounded automatic retry rounds when a previously-synced account encounters
/// a non-serious certificate rejection (for example a rolling certificate
/// rotation across load-balanced nodes, clock skew, or a captive portal). TLS
/// aborts before sending credentials, so retrying carries no credential or
/// lockout risk.
pub(super) const MAX_CERT_REJECTION_RETRIES: u32 = 4;
const CERT_RETRY_DELAYS: [Duration; MAX_CERT_REJECTION_RETRIES as usize] = [
    Duration::from_secs(15),
    Duration::from_secs(60),
    Duration::from_secs(180),
    Duration::from_secs(300),
];
/// Retry delay after consecutive transient failures: exponential from 1s,
/// capped at 5 minutes, with jitter so accounts do not retry in lockstep
/// (docs/architecture/mail-sync.md §2).
fn backoff(failures: u32) -> Duration {
    with_jitter(Duration::from_secs(1u64 << failures.min(9)).min(Duration::from_secs(300)))
}

/// [`backoff`] after the server refused a sign-in for having too many
/// connections open: it needs a while to notice that some have closed.
fn crowded_backoff(failures: u32) -> Duration {
    backoff(failures).max(with_jitter(Duration::from_secs(20)))
}

fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SyncPhase {
    Syncing,
    Idle,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SyncFailureCode {
    /// The server rejected the login. Not retried until the account changes.
    Authentication,
    /// An OAuth mailbox must be signed in again. Not retried until then.
    SignInRequired,
    /// The server is limiting sign-ins or is briefly unavailable. The
    /// credentials are not in question; retried like a network failure.
    ServerBusy,
    /// Provider security policy; only an explicit refresh/settings change retries.
    ProviderPolicy,
    /// The saved password was confirmed for other settings and needs re-entry.
    CredentialUntrusted,
    CredentialMissing,
    Network,
    Proxy,
    Tls,
    /// The system refused the server certificate. Previously-synced accounts
    /// retry a few times for non-serious rejections (such as a rolling renewal
    /// or captive portal) before stopping; users can retry via refresh or
    /// connection check without editing settings.
    Certificate,
    Timeout,
    /// The server lacks something required, such as STARTTLS.
    Unsupported,
    Protocol,
    /// A folder refused opening or folder commands with a completed `NO`/`BAD`.
    FolderUnavailable,
    FlagsIncomplete,
    Storage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SyncFailure {
    pub code: SyncFailureCode,
    pub message: String,
    /// Sanitized protocol or network reason, for display only.
    pub detail: Option<String>,
    /// Fixed classification when `code == SyncFailureCode::Certificate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub certificate_problem: Option<CertificateProblem>,
    /// Whether the worker will try again on its own.
    pub will_retry: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum FolderSyncPhase {
    Waiting,
    Syncing,
    Idle,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderSyncState {
    pub folder_id: String,
    pub phase: FolderSyncPhase,
    pub last_synced_at: Option<String>,
    pub failure: Option<SyncFailure>,
    /// RFC 3339 time the current run of failures began; cleared on success.
    /// Survives round boundaries so a host can wait before showing a
    /// retryable failure that may just be a network blip.
    pub failure_since: Option<String>,
    pub data_revision: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountSyncState {
    pub account_id: String,
    pub mailbox_source_id: Option<String>,
    /// Incremented synchronously whenever account settings restart the worker.
    pub generation: u32,
    /// Event order within the worker generation.
    pub sequence: u32,
    /// Complete LIST commits; consumers refresh the folder tree on change.
    pub folder_revision: u32,
    pub folders: Vec<FolderSyncState>,
    pub phase: SyncPhase,
    /// RFC 3339 time of the last entirely successful round in this session.
    pub last_synced_at: Option<String>,
    pub failure: Option<SyncFailure>,
    /// RFC 3339 time the current run of retryable failures began; cleared by a
    /// fully successful round or a new worker generation.
    pub failure_since: Option<String>,
}

/// What a finished write-back round tells the host. Not part of the sync state:
/// it is a one-off, so a late or missed delivery only means a missed notice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FlagWriteBack {
    pub account_id: String,
    /// Changes the server confirmed; the list's "waiting" markers may clear.
    #[ts(type = "number")]
    pub sent: u32,
    /// Starred changes kept on this device only because the folder cannot store
    /// the flag.
    #[ts(type = "number")]
    pub local_only_stars: u32,
}

/// Scheduled deletions a write-back round carried out or gave back. Lists of
/// the account refetch; a non-zero `given_back` means messages the user
/// deleted are showing again and the host should say so.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MessagesDeleted {
    pub account_id: String,
    #[ts(type = "number")]
    pub deleted: u32,
    #[ts(type = "number")]
    pub given_back: u32,
}

/// Scheduled moves a write-back round carried out or gave back. Lists of the
/// account refetch; a non-zero `given_back` means messages the user moved show
/// in their source folder again and the host should say so.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MessagesMoved {
    pub account_id: String,
    #[ts(type = "number")]
    pub moved: u32,
    #[ts(type = "number")]
    pub given_back: u32,
    #[ts(type = "number")]
    pub pending: u32,
    #[ts(type = "number")]
    pub unresolved: u32,
}

impl MessagesMoved {
    /// A local change invalidates the batch snapshot without reporting any
    /// remote moves. Other sessions must re-read the current version too.
    pub(crate) fn refresh(account_id: String) -> Self {
        Self {
            account_id,
            moved: 0,
            given_back: 0,
            pending: 0,
            unresolved: 0,
        }
    }
}

#[derive(Clone)]
pub(super) struct WorkerToken {
    pub(super) account_id: String,
    pub(super) source: String,
    pub(super) backend: crate::accounts::backend::MailBackend,
    pub(super) revision: u32,
    generation: u32,
}

impl WorkerToken {
    #[cfg(test)]
    pub(super) fn test_token(
        account_id: String,
        source: String,
        backend: crate::accounts::backend::MailBackend,
        revision: u32,
    ) -> Self {
        Self {
            account_id,
            source,
            backend,
            revision,
            generation: 1,
        }
    }

    pub(super) fn is_ews(&self) -> bool {
        self.backend == crate::accounts::backend::MailBackend::Ews
    }
    pub(super) fn is_graph(&self) -> bool {
        self.backend == crate::accounts::backend::MailBackend::Graph
    }
}

type OfflineNotifier = Arc<dyn Fn(&str) + Send + Sync>;

pub(super) struct Shared {
    maintenance: Option<Arc<tokio::sync::Notify>>,
    bodies: Weak<super::bodies::BodyManager>,
    readers: Option<Weak<crate::accounts::ReadServicePool>>,
    service: Weak<Mutex<AccountService>>,
    states: Mutex<HashMap<String, AccountSyncState>>,
    global_sync_window: Mutex<SyncWindow>,
    global_sync_interval: Mutex<SyncInterval>,
    /// Currently open selectable remote folder per account (at most one active
    /// folder overall from the UI workbench), included in fast rounds.
    focused_folders: Mutex<HashMap<String, String>>,
    pub(super) events: Events,
    /// Notified after a sync round or backfill turn stored headers, so folders
    /// kept offline can queue newly arrived mail.
    offline_notifier: Mutex<Option<OfflineNotifier>>,
    /// Per-account write-back notify handles so sync workers can wake write-back
    /// when incoming mail rules queue flags, moves, or deletions.
    writer_wakers: Mutex<HashMap<String, Arc<tokio::sync::Notify>>>,
    /// Accounts whose current worker generation is running a single-shot manual
    /// recovery from a stopped `Authentication` state and has not yet
    /// authenticated round 1 (suppresses concurrent write-back / push logins).
    pending_single_shot_auth: Mutex<HashMap<String, u32>>,
    /// How the servers currently treat sign-ins, shared with every other
    /// connection of the accounts.
    sign_ins: Arc<SignInGates>,
}

impl Shared {
    #[cfg(test)]
    pub(super) fn test_shared(service: &Arc<Mutex<AccountService>>, events: Events) -> Arc<Self> {
        Arc::new(Self {
            service: Arc::downgrade(service),
            states: Mutex::new(HashMap::new()),
            global_sync_window: Mutex::new(SyncWindow::Days30),
            global_sync_interval: Mutex::new(SyncInterval::Minute1),
            focused_folders: Mutex::new(HashMap::new()),
            events,
            offline_notifier: Mutex::new(None),
            maintenance: None,
            readers: None,
            bodies: Weak::new(),
            writer_wakers: Mutex::new(HashMap::new()),
            pending_single_shot_auth: Mutex::new(HashMap::new()),
            sign_ins: crate::accounts::lock_service(service).sign_ins.clone(),
        })
    }

    #[cfg(test)]
    pub(super) fn test_init_account(&self, account_id: &str, mailbox_source_id: &str) {
        self.states.lock().unwrap().insert(
            account_id.to_owned(),
            AccountSyncState {
                account_id: account_id.to_owned(),
                mailbox_source_id: Some(mailbox_source_id.to_owned()),
                generation: 1,
                phase: SyncPhase::Syncing,
                last_synced_at: None,
                failure: None,
                failure_since: None,
                folder_revision: 0,
                sequence: 0,
                folders: Vec::new(),
            },
        );
    }

    #[cfg(test)]
    pub(super) fn test_folder_revision(&self, account_id: &str, folder_id: &str) -> u32 {
        self.states
            .lock()
            .unwrap()
            .get(account_id)
            .and_then(|state| {
                state
                    .folders
                    .iter()
                    .find(|folder| folder.folder_id == folder_id)
            })
            .map(|folder| folder.data_revision)
            .unwrap_or(0)
    }

    /// Whether side connections (write-back, push watchers) must stay quiet
    /// for this account because it is stopped (`!will_retry`), cooling down on
    /// an `Authentication` or `Certificate` retry, or awaiting single-shot
    /// manual recovery confirmation.
    pub(super) fn blocks_side_connections(&self, account_id: &str) -> bool {
        if self
            .pending_single_shot_auth
            .lock()
            .is_ok_and(|pending| pending.contains_key(account_id))
        {
            return true;
        }
        self.states.lock().is_ok_and(|states| {
            states
                .get(account_id)
                .and_then(|state| state.failure.as_ref())
                .is_some_and(|failure| {
                    !failure.will_retry
                        || matches!(
                            failure.code,
                            SyncFailureCode::Authentication | SyncFailureCode::Certificate
                        )
                })
        })
    }

    pub(super) async fn move_checks(
        self: &Arc<Self>,
        token: &WorkerToken,
        after: String,
    ) -> Result<Vec<crate::storage::moves::checks::Check>, SyncError> {
        let account = token.account_id.clone();
        let source = token.source.clone();
        let Some(pool) = &self.readers else {
            return with_store(self, token, move |service| {
                service.storage().move_checks(&account, &source, &after)
            })
            .await;
        };
        let pool = pool.upgrade().ok_or(SyncError::Closed)?;
        let revision = token.revision;
        let result = tokio::task::spawn_blocking(move || {
            let service = pool.checkout()?;
            let identity = service.sync_identity(&account)?;
            if identity.revision != revision || identity.mailbox_source_id != source {
                return Err(SyncError::Stale);
            }
            service
                .storage()
                .move_checks(&account, &source, &after)
                .map_err(SyncError::Storage)
        })
        .await
        .map_err(|_| SyncError::Closed)??;
        if !self.states.lock().is_ok_and(|states| {
            states
                .get(&token.account_id)
                .is_some_and(|s| Self::active(s, token))
        }) || self.policy_blocked(token)
        {
            return Err(SyncError::Stale);
        }
        Ok(result)
    }

    pub(super) fn wake_writer(&self, account_id: &str) {
        if self.blocks_side_connections(account_id) {
            return;
        }
        if let Ok(wakers) = self.writer_wakers.lock()
            && let Some(wake) = wakers.get(account_id)
        {
            wake.notify_one();
        }
    }

    pub(super) fn emit_rule_effects(&self, effects: &crate::storage::rules::IncomingRuleEffects) {
        for account_id in &effects.wake_accounts {
            self.wake_writer(account_id);
        }
        if effects.affected.changed_count > 0 {
            let kind = if effects.tags_changed {
                crate::events::MailStateChangeKind::Tags
            } else {
                crate::events::MailStateChangeKind::Flags
            };
            self.events.emit(&CoreEvent::MailStateChanged(
                crate::events::MailStateChanged {
                    account_ids: effects.affected.account_ids.clone(),
                    email_ids: effects.affected.email_ids.clone(),
                    source: crate::events::MailChangeSource::User,
                    kind,
                    changed_count: effects.affected.changed_count,
                    undo_token: None,
                },
            ));
        }
    }

    pub(super) fn notify_offline(&self, account_id: &str) {
        let notifier = self
            .offline_notifier
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(notifier) = notifier {
            notifier(account_id);
        }
    }

    pub(super) fn global_sync_window(&self) -> SyncWindow {
        self.global_sync_window
            .lock()
            .map_or(SyncWindow::Days30, |guard| *guard)
    }

    pub(super) fn set_global_sync_window(&self, window: SyncWindow) {
        if let Ok(mut guard) = self.global_sync_window.lock() {
            *guard = window;
        }
    }

    pub(super) fn global_sync_interval(&self) -> SyncInterval {
        self.global_sync_interval
            .lock()
            .map_or(SyncInterval::Minute1, |guard| *guard)
    }

    pub(super) fn set_global_sync_interval(&self, interval: SyncInterval) {
        if let Ok(mut guard) = self.global_sync_interval.lock() {
            *guard = interval;
        }
    }

    pub(super) fn effective_sync_interval(&self, account_id: &str) -> SyncInterval {
        let global = self.global_sync_interval();
        let Some(service) = self.service.upgrade() else {
            return global;
        };
        let service = crate::accounts::lock_service(&service);
        service
            .sync_identity(account_id)
            .ok()
            .and_then(|identity| identity.sync_interval)
            .unwrap_or(global)
    }

    pub(super) fn focused_folder(&self, account_id: &str) -> Option<String> {
        self.focused_folders
            .lock()
            .ok()
            .and_then(|map| map.get(account_id).cloned())
    }

    pub(super) fn bump_folder_revision(&self, token: &WorkerToken, folder_id: &str) {
        self.folder_update(token, folder_id, |folder| {
            folder.data_revision = folder.data_revision.saturating_add(1);
        });
    }

    pub(super) fn emit_backfill_tasks(&self) {
        let Some(service) = self.service.upgrade() else {
            return;
        };
        let tasks = crate::accounts::lock_service(&service)
            .backfill_tasks()
            .unwrap_or_default();
        self.events.emit(&CoreEvent::Backfill(tasks));
    }

    fn active(state: &AccountSyncState, token: &WorkerToken) -> bool {
        state.generation == token.generation
            && state.mailbox_source_id.as_deref() == Some(token.source.as_str())
    }

    fn update(&self, token: &WorkerToken, change: impl FnOnce(&mut AccountSyncState)) {
        let state = {
            let Ok(mut states) = self.states.lock() else {
                return;
            };
            let Some(state) = states.get_mut(&token.account_id) else {
                return;
            };
            if !Self::active(state, token) {
                return;
            }
            // A policy refusal remains visible until an explicit restart. A
            // concurrent header round cannot hide a write-back refusal with Idle.
            let policy = state
                .failure
                .as_ref()
                .filter(|failure| failure.code == SyncFailureCode::ProviderPolicy)
                .cloned();
            change(state);
            if let Some(policy) = policy {
                state.phase = SyncPhase::Failed;
                state.failure = Some(policy);
            }
            state.sequence = state.sequence.saturating_add(1);
            state.clone()
        };
        // The monotonic token lets consumers reject any reordered delivery.
        self.events.emit(&CoreEvent::Sync(state));
    }

    fn policy_blocked(&self, token: &WorkerToken) -> bool {
        self.states.lock().is_ok_and(|states| {
            states.get(&token.account_id).is_some_and(|state| {
                Self::active(state, token)
                    && state
                        .failure
                        .as_ref()
                        .is_some_and(|failure| failure.code == SyncFailureCode::ProviderPolicy)
            })
        })
    }

    fn block_policy(&self, token: &WorkerToken) {
        self.update(token, |state| {
            state.phase = SyncPhase::Failed;
            state.failure = Some(failure(SyncFailureCode::ProviderPolicy, None, false));
        });
    }

    pub(super) fn folder_update(
        &self,
        token: &WorkerToken,
        folder_id: &str,
        change: impl FnOnce(&mut FolderSyncState),
    ) {
        self.update(token, |state| {
            if let Some(folder) = state
                .folders
                .iter_mut()
                .find(|folder| folder.folder_id == folder_id)
            {
                change(folder);
            }
        });
    }

    // A folder replacement may be the last writer for a batch. Deliver its
    // committed effects after dropping both the account and generation locks.
    pub(super) fn folder_moves_done(
        &self,
        token: &WorkerToken,
        changes: crate::storage::moves::FolderMoveChanges,
    ) {
        if changes.returned == 0 && changes.unresolved == 0 {
            return;
        }
        self.writeback_done(
            token,
            &writeback::WriteBackReport {
                moves_given_back: changes.returned,
                moves_unresolved: changes.unresolved,
                ..Default::default()
            },
        );
        if changes.returned > 0 {
            self.wake_writer(&token.account_id);
        }
    }

    pub(super) fn writeback_done(&self, token: &WorkerToken, report: &writeback::WriteBackReport) {
        let still_current = self.states.lock().is_ok_and(|states| {
            states
                .get(&token.account_id)
                .is_some_and(|state| Self::active(state, token))
        });
        if !still_current {
            return;
        }
        if report.sent > 0 || report.local_only_stars > 0 {
            self.events.emit(&CoreEvent::FlagWriteBack(FlagWriteBack {
                account_id: token.account_id.clone(),
                sent: report.sent as u32,
                local_only_stars: report.local_only_stars as u32,
            }));
        }
        if report.deleted > 0 || report.deletions_given_back > 0 {
            self.events.emit(&CoreEvent::Deletions(MessagesDeleted {
                account_id: token.account_id.clone(),
                deleted: report.deleted as u32,
                given_back: report.deletions_given_back as u32,
            }));
        }
        if report.moved > 0
            || report.moves_given_back > 0
            || report.moves_pending > 0
            || report.moves_unresolved > 0
        {
            if let Some(notify) = &self.maintenance {
                notify.notify_one();
            }
            if let Some(bodies) = self.bodies.upgrade() {
                bodies.retire_moved(&token.account_id);
            }
            self.events.emit(&CoreEvent::Moves(MessagesMoved {
                account_id: token.account_id.clone(),
                moved: report.moved as u32,
                given_back: report.moves_given_back as u32,
                pending: report.moves_pending as u32,
                unresolved: report.moves_unresolved as u32,
            }));
        }
    }

    /// Tells the host about new mail found in one folder of a current worker,
    /// and the diagnostic log how much of what was stored counted as new.
    pub(super) async fn announce(
        self: &Arc<Self>,
        token: &WorkerToken,
        folder_id: &str,
        stored: StoredMail,
        arrivals: Vec<NewMailMessage>,
        mut checks: crate::events::NotificationChecks,
    ) {
        let log = (stored.total > 0)
            .then(|| self.events.diagnostics())
            .flatten();
        if arrivals.is_empty() && log.is_none() {
            return;
        }
        let id = token.account_id.clone();
        let source = token.source.clone();
        let folder = folder_id.to_owned();
        let arrived = arrivals.len();
        let logged = log.is_some();
        let Ok((inbox, inbox_mail, notification_mail, checks)) =
            with_store(self, token, move |service| {
                let inbox = logged
                    && service
                        .inbox_folder_ids(&id, &source)
                        .is_ok_and(|ids| ids.contains(&folder));
                if arrivals.is_empty() {
                    return Ok((inbox, None, None, checks));
                }
                let account = service.get(&id)?;
                let (inbox_mail, notification_mail) = service.prepare_inbox_arrivals(
                    &id,
                    account.display_name,
                    arrivals,
                    &mut checks,
                )?;
                Ok((inbox, inbox_mail, notification_mail, checks))
            })
            .await
        else {
            return;
        };
        if let Some(sink) = log {
            log_new_mail(
                &sink,
                &token.account_id,
                token_backend(token),
                folder_alias(folder_id),
                inbox,
                stored,
                AnnouncedMail::new(arrived, inbox_mail.as_ref(), notification_mail.as_ref()),
            );
        }
        if let Some(inbox_mail) = inbox_mail {
            self.events.on_inbox_arrivals(&inbox_mail);
        }
        if let Some(notification_mail) = notification_mail {
            self.events.on_new_mail(
                notification_mail,
                crate::events::NewMailEvidence {
                    mailbox_source_id: &token.source,
                    checks: &checks,
                },
            );
        }
    }

    fn begin_round_for(&self, token: &WorkerToken, only_folders: Option<&HashSet<String>>) {
        self.update(token, |state| {
            state.phase = SyncPhase::Syncing;
            state.failure = None;
            for folder in &mut state.folders {
                // On fast rounds only participating folders reset to Waiting;
                // skipped folders preserve their last phase, timestamps, and
                // isolated failure state without flickering.
                if only_folders.is_none_or(|ids| ids.contains(&folder.folder_id)) {
                    folder.phase = FolderSyncPhase::Waiting;
                    folder.failure = None;
                }
            }
        });
    }

    #[cfg(test)]
    pub(super) fn reconcile_targets(
        &self,
        token: &WorkerToken,
        targets: &[(String, String)],
        listed: bool,
    ) {
        self.reconcile_targets_with_preserved(token, targets, &HashSet::new(), listed);
    }

    pub(super) fn reconcile_targets_with_preserved(
        &self,
        token: &WorkerToken,
        targets: &[(String, String)],
        preserved_ids: &HashSet<String>,
        listed: bool,
    ) {
        self.update(token, |state| {
            let mut old: HashMap<_, _> = state
                .folders
                .drain(..)
                .map(|folder| (folder.folder_id.clone(), folder))
                .collect();
            state.folders = targets
                .iter()
                .map(|(id, _)| {
                    old.remove(id).unwrap_or_else(|| FolderSyncState {
                        folder_id: id.clone(),
                        phase: FolderSyncPhase::Waiting,
                        last_synced_at: None,
                        failure: None,
                        failure_since: None,
                        data_revision: 0,
                    })
                })
                .collect();
            if !preserved_ids.is_empty() {
                let mut retained: Vec<FolderSyncState> = old
                    .into_iter()
                    .filter(|(id, _)| preserved_ids.contains(id))
                    .map(|(_, mut folder)| {
                        if folder.phase == FolderSyncPhase::Waiting {
                            folder.phase = FolderSyncPhase::Idle;
                        }
                        folder
                    })
                    .collect();
                retained.sort_by(|a, b| a.folder_id.cmp(&b.folder_id));
                state.folders.extend(retained);
            }
            if listed {
                state.folder_revision = state.folder_revision.saturating_add(1);
            }
        });
    }
}

/// Which cached `STATUS` snapshots should be discarded on the next round so
/// flags (such as `\Flagged`) that `STATUS` cannot reflect are reconciled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Reconcile {
    pub(super) all: bool,
    pub(super) inbox: bool,
}

/// Signal into an account's sync worker, optionally forcing a full flag/header
/// reconciliation instead of skipping folders whose `STATUS` looks unchanged.
#[derive(Default)]
pub(super) struct SyncWake {
    notify: tokio::sync::Notify,
    reconcile_all: AtomicBool,
    reconcile_inbox: AtomicBool,
    reset_backoff: AtomicBool,
    manual_refresh: AtomicBool,
    pending_hot_wake: AtomicBool,
    requested_folders: Mutex<HashSet<String>>,
    last_requested_at: Mutex<HashMap<String, Instant>>,
}

impl SyncWake {
    pub(super) fn notify(&self) {
        self.pending_hot_wake.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    pub(super) fn notify_reconcile_all(&self) {
        if let Ok(mut last) = self.last_requested_at.lock() {
            last.clear();
        }
        self.reconcile_all.store(true, Ordering::Release);
        self.pending_hot_wake.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    pub(super) fn notify_manual_refresh(&self) {
        self.manual_refresh.store(true, Ordering::Release);
        self.notify_reconcile_all();
    }

    /// Marks the initial round of a freshly spawned worker as an explicit
    /// manual refresh without storing a leftover `Notify` permit that would
    /// prematurely wake `wait_for_next_round` after round 1 completes.
    pub(super) fn seed_manual_refresh(&self) {
        if let Ok(mut last) = self.last_requested_at.lock() {
            last.clear();
        }
        self.manual_refresh.store(true, Ordering::Release);
        self.reconcile_all.store(true, Ordering::Release);
        self.pending_hot_wake.store(true, Ordering::Release);
    }

    pub(super) fn take_manual_refresh(&self) -> bool {
        self.manual_refresh.swap(false, Ordering::AcqRel)
    }

    pub(super) fn notify_reconcile_inbox(&self) {
        self.reconcile_inbox.store(true, Ordering::Release);
        self.pending_hot_wake.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    pub(super) fn notify_network_online(&self) {
        self.reset_backoff.store(true, Ordering::Release);
        self.reconcile_inbox.store(true, Ordering::Release);
        self.pending_hot_wake.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    pub(super) fn take_reset_backoff(&self) -> bool {
        self.reset_backoff.swap(false, Ordering::AcqRel)
    }

    pub(super) fn has_reset_backoff(&self) -> bool {
        self.reset_backoff.load(Ordering::Acquire)
    }

    pub(super) fn request_folder(&self, folder_id: &str) -> bool {
        let now = Instant::now();
        {
            let Ok(mut last) = self.last_requested_at.lock() else {
                return false;
            };
            if let Some(previous) = last.get(folder_id)
                && now.saturating_duration_since(*previous) < ON_DEMAND_FOLDER_COOLDOWN
            {
                return false;
            }
            last.insert(folder_id.to_owned(), now);
        }
        if let Ok(mut requested) = self.requested_folders.lock() {
            requested.insert(folder_id.to_owned());
        }
        self.pending_hot_wake.store(true, Ordering::Release);
        self.notify.notify_one();
        true
    }

    pub(super) fn take_requested_folders(&self) -> HashSet<String> {
        self.requested_folders
            .lock()
            .map(|mut requested| std::mem::take(&mut *requested))
            .unwrap_or_default()
    }

    pub(super) fn notify_backfill(&self) {
        self.notify.notify_one();
    }

    pub(super) fn has_pending_hot_wake(&self) -> bool {
        self.pending_hot_wake.load(Ordering::Acquire)
    }

    pub(super) fn notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.notify.notified()
    }

    pub(super) fn take_reconcile(&self) -> Reconcile {
        self.pending_hot_wake.store(false, Ordering::Release);
        Reconcile {
            all: self.reconcile_all.swap(false, Ordering::AcqRel),
            inbox: self.reconcile_inbox.swap(false, Ordering::AcqRel),
        }
    }
}

fn apply_reconcile(
    memory: &mut messages::FolderMemory,
    targets: &[(String, String)],
    reconcile: Reconcile,
) {
    if reconcile.all {
        memory.clear();
    } else if reconcile.inbox {
        for (folder_id, remote_name) in targets {
            if remote_name.eq_ignore_ascii_case("INBOX") {
                memory.remove(folder_id);
            }
        }
    }
}

pub(crate) struct SyncManager {
    shared: Arc<Shared>,
    runtime: Handle,
    /// Serializes registration with removal, including delayed starts from a
    /// create or connection update that committed before the removal.
    retired: Mutex<HashSet<String>>,
    workers: Mutex<HashMap<String, JoinHandle<()>>>,
    /// Ends the wait between rounds early when the user asks for a refresh.
    wakers: Arc<Mutex<HashMap<String, Arc<SyncWake>>>>,
    /// One write-back worker per account, beside its sync worker.
    writers: Mutex<HashMap<String, Writer>>,
    /// Per-account async lock serializing write-back rounds with direct remote
    /// folder DDL and folder-empty operations so neither races the other.
    write_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// IDLE watchers, shared with the sleep ticker.
    watchers: Arc<Mutex<HashMap<String, Watcher>>>,
    /// Per-account current worker tokens & push health senders so sync interval
    /// changes can start/stop watchers without rebuilding the whole worker.
    worker_tokens: Mutex<HashMap<String, WorkerToken>>,
    watcher_healths: Mutex<HashMap<String, Arc<tokio::sync::watch::Sender<IdleHealth>>>>,
    /// Last applied effective sync interval per account so transitions out of
    /// `Manual` wake the worker immediately instead of waiting on an old timer.
    effective_intervals: Arc<Mutex<HashMap<String, SyncInterval>>>,
    sleep_watch: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// How the app is being used, as the host last said. Every worker watches
    /// it: coming to the front starts a fast round right away (unless Manual).
    activity: tokio::sync::watch::Sender<Activity>,
    /// Monotonic counter bumped whenever sync interval settings change so
    /// sleeping workers recalculate their wait immediately.
    config_rev: tokio::sync::watch::Sender<u64>,
    last_online_wake: Mutex<Option<Instant>>,
}

/// An account's write-back task and the signal that wakes it.
type Writer = (JoinHandle<()>, Arc<tokio::sync::Notify>);

/// An account's IDLE watcher task and the handle to signal it.
type Watcher = (JoinHandle<()>, Arc<IdleControl>);

/// How long a stopping watcher gets for DONE + LOGOUT before it is aborted.
const WATCHER_GRACE: Duration = Duration::from_secs(5);

/// The machine slept: every connection is probably dead and the polls it
/// interrupted are overdue. Reconnect IDLE at once and run a sync round for
/// accounts that are not configured for Manual sync.
fn wake_after_sleep(
    shared: &Shared,
    watchers: &Mutex<HashMap<String, Watcher>>,
    wakers: &Mutex<HashMap<String, Arc<SyncWake>>>,
) {
    if let Ok(watchers) = watchers.lock() {
        for (_, control) in watchers.values() {
            control.reconnect.notify_one();
        }
    }
    let candidates: Vec<(String, Arc<SyncWake>)> = wakers
        .lock()
        .map(|wakers| {
            wakers
                .iter()
                .map(|(id, wake)| (id.clone(), wake.clone()))
                .collect()
        })
        .unwrap_or_default();
    for (account_id, wake) in candidates {
        if !shared.effective_sync_interval(&account_id).is_manual() {
            wake.notify_reconcile_all();
        }
    }
}

impl SyncManager {
    pub(crate) fn with_readers(
        mut self,
        readers: &Arc<crate::accounts::ReadServicePool>,
        maintenance: Arc<tokio::sync::Notify>,
        bodies: &Arc<super::bodies::BodyManager>,
    ) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.readers = Some(Arc::downgrade(readers));
            shared.maintenance = Some(maintenance);
            shared.bodies = Arc::downgrade(bodies);
        }
        self
    }

    pub(crate) fn new(
        service: Arc<Mutex<AccountService>>,
        runtime: Handle,
        events: Events,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                service: Arc::downgrade(&service),
                states: Mutex::new(HashMap::new()),
                global_sync_window: Mutex::new(SyncWindow::Days30),
                global_sync_interval: Mutex::new(SyncInterval::Minute1),
                focused_folders: Mutex::new(HashMap::new()),
                events,
                offline_notifier: Mutex::new(None),
                maintenance: None,
                readers: None,
                bodies: Weak::new(),
                writer_wakers: Mutex::new(HashMap::new()),
                pending_single_shot_auth: Mutex::new(HashMap::new()),
                sign_ins: crate::accounts::lock_service(&service).sign_ins.clone(),
            }),
            runtime,
            retired: Mutex::new(HashSet::new()),
            workers: Mutex::new(HashMap::new()),
            wakers: Arc::new(Mutex::new(HashMap::new())),
            writers: Mutex::new(HashMap::new()),
            write_locks: Mutex::new(HashMap::new()),
            watchers: Arc::new(Mutex::new(HashMap::new())),
            worker_tokens: Mutex::new(HashMap::new()),
            watcher_healths: Mutex::new(HashMap::new()),
            effective_intervals: Arc::new(Mutex::new(HashMap::new())),
            sleep_watch: Mutex::new(None),
            activity: tokio::sync::watch::channel(Activity::default()).0,
            config_rev: tokio::sync::watch::channel(0u64).0,
            last_online_wake: Mutex::new(None),
        }
    }

    /// Starts the one ticker that notices the machine sleeping. Separate from
    /// `new` so the clocks stay injectable and tests do not run a ticker.
    pub(crate) fn watch_for_sleep(&self) {
        let shared = self.shared.clone();
        let watchers = self.watchers.clone();
        let wakers = self.wakers.clone();
        let ticker = self.runtime.spawn(idle::sleep_ticker(
            SystemTime::now,
            Instant::now,
            move || wake_after_sleep(&shared, &watchers, &wakers),
        ));
        if let Ok(mut slot) = self.sleep_watch.lock()
            && let Some(old) = slot.replace(ticker)
        {
            old.abort();
        }
    }

    /// What the workers were last told; in front until a host says otherwise.
    pub(crate) fn activity(&self) -> Activity {
        *self.activity.borrow()
    }

    /// Tells every worker how the app is being used. Only a real change wakes
    /// them, so a host may repeat itself freely.
    pub(crate) fn set_activity(&self, activity: Activity) {
        self.activity.send_if_modified(|current| {
            let changed = *current != activity;
            *current = activity;
            changed
        });
    }

    /// Returns the per-account async lock shared by write-back rounds and
    /// interactive remote folder mutations (create / rename / delete / empty).
    pub(crate) fn account_write_lock(&self, account_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .write_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks
            .entry(account_id.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// Publishes a folder list change to subscribers after an interactive
    /// folder creation, rename, or deletion, optionally waking header sync so
    /// newly moved Trash messages reconcile promptly.
    pub(crate) fn notify_folders_changed(&self, account_id: &str, wake_sync: bool) {
        let snapshot = {
            let Ok(mut states) = self.shared.states.lock() else {
                return;
            };
            let Some(state) = states.get_mut(account_id) else {
                return;
            };
            state.folder_revision = state.folder_revision.saturating_add(1);
            state.sequence = state.sequence.saturating_add(1);
            state.clone()
        };
        self.shared.events.emit(&CoreEvent::Sync(snapshot));
        if wake_sync
            && let Some(wake) = self
                .wakers
                .lock()
                .ok()
                .and_then(|wakers| wakers.get(account_id).cloned())
        {
            wake.notify();
        }
    }

    /// Publishes a single folder's data revision bump (for example after
    /// emptying Trash or Junk) so readers refresh immediately.
    pub(crate) fn notify_folder_data_changed(&self, account_id: &str, folder_id: &str) {
        let snapshot = {
            let Ok(mut states) = self.shared.states.lock() else {
                return;
            };
            let Some(state) = states.get_mut(account_id) else {
                return;
            };
            if let Some(folder) = state
                .folders
                .iter_mut()
                .find(|folder| folder.folder_id == folder_id)
            {
                folder.data_revision = folder.data_revision.saturating_add(1);
            }
            state.folder_revision = state.folder_revision.saturating_add(1);
            state.sequence = state.sequence.saturating_add(1);
            state.clone()
        };
        self.shared.events.emit(&CoreEvent::Sync(snapshot));
    }

    /// Tells the account's write-back worker that a local change is waiting.
    pub(crate) fn changes_waiting(&self, account_id: &str) {
        if self.shared.blocks_side_connections(account_id) {
            return;
        }
        if let Ok(writers) = self.writers.lock()
            && let Some((_, wake)) = writers.get(account_id)
        {
            wake.notify_one();
        }
    }

    fn start_writer(&self, account_id: &str, token: WorkerToken, wake_immediately: bool) {
        let Ok(mut writers) = self.writers.lock() else {
            return;
        };
        if let Some((worker, _)) = writers.remove(account_id) {
            worker.abort();
        }
        let wake = Arc::new(tokio::sync::Notify::new());
        if let Ok(mut wakers) = self.shared.writer_wakers.lock() {
            wakers.insert(account_id.to_owned(), wake.clone());
        }
        // A change made before the worker existed (or before a restart) is
        // picked up by the first round, except during a single-shot auth
        // recovery where write-back waits for round 1 to authenticate first.
        if wake_immediately {
            wake.notify_one();
        }
        let service = self.shared.service.clone();
        let shared = self.shared.clone();
        let sync_wakers = self.wakers.clone();
        let account = account_id.to_owned();
        let signal = wake.clone();
        let write_lock = self.account_write_lock(account_id);
        let handle = self.runtime.spawn(async move {
            let mut failures = 0u32;
            let mut oauth_rejections = 0u32;
            loop {
                signal.notified().await;
                loop {
                    let Some(service) = service.upgrade() else {
                        return;
                    };
                    // A stale worker (account edited, generation replaced) stops.
                    let live = shared.states.lock().is_ok_and(|states| {
                        states
                            .get(&token.account_id)
                            .is_some_and(|state| Shared::active(state, &token))
                    });
                    if !live || shared.policy_blocked(&token) {
                        return;
                    }
                    if shared.blocks_side_connections(&token.account_id) {
                        break;
                    }
                    let end = {
                        let _guard = write_lock.lock().await;
                        writeback::run_round(&service, &account).await
                    };
                    let report = end.report();
                    if report.has_news() {
                        shared.writeback_done(&token, report);
                    }
                    // The messages land in Trash and folder counts move;
                    // let the header sync pick that up now.
                    if (report.deleted > 0 || report.moved > 0 || report.moves_pending > 0)
                        && let Some(sync) = sync_wakers
                            .lock()
                            .ok()
                            .and_then(|wakers| wakers.get(&account).cloned())
                    {
                        sync.notify();
                    }
                    match end {
                        writeback::RoundEnd::Done(report) => {
                            failures = 0;
                            oauth_rejections = 0;
                            // Read / starred changes made while a message was
                            // moving wait for it to land, and a backlog larger
                            // than one write-back batch continues right away.
                            if report.moved > 0 || report.moves_given_back > 0 || report.has_more {
                                continue;
                            }
                            // A deletion still in its undo window wakes the
                            // worker when it falls due.
                            let Some(due) = report.next_deletion_in else {
                                break;
                            };
                            tokio::select! {
                                () = tokio::time::sleep(due) => {}
                                () = signal.notified() => {}
                            }
                        }
                        writeback::RoundEnd::Retry(_) => {
                            // Another change cannot get through any earlier
                            // while the server limits sign-ins.
                            if let Some(gate) = shared.sign_ins.paused(&account) {
                                gate.opened().await;
                                continue;
                            }
                            let wait = writeback::retry_delay(failures);
                            failures = failures.saturating_add(1);
                            // A new change ends the wait early.
                            tokio::select! {
                                () = tokio::time::sleep(wait) => {}
                                () = signal.notified() => {}
                            }
                        }
                        writeback::RoundEnd::OAuthRejected(_) => {
                            if oauth_rejections >= MAX_OAUTH_REJECTION_RETRIES {
                                break;
                            }
                            oauth_rejections = oauth_rejections.saturating_add(1);
                            let wait = writeback::retry_delay(failures);
                            failures = failures.saturating_add(1);
                            tokio::select! {
                                () = tokio::time::sleep(wait) => {}
                                () = signal.notified() => {}
                            }
                        }
                        writeback::RoundEnd::Blocked(_) => break,
                        writeback::RoundEnd::ProviderPolicy(_) => {
                            shared.block_policy(&token);
                            return;
                        }
                    }
                }
            }
        });
        writers.insert(account_id.to_owned(), (handle, wake));
    }

    fn oauth_grant_still_usable(&self, account_id: &str) -> bool {
        let Some(service) = self.shared.service.upgrade() else {
            return false;
        };
        let service = crate::accounts::lock_service(&service);
        service.oauth_grant_usable(account_id)
    }

    /// Starts the next round of an account's worker now instead of after its
    /// wait or backoff. A recognized provider policy, a stopped
    /// `authentication` or `certificate` failure, or a stopped `signInRequired`
    /// failure whose OAuth grant still has a usable refresh token is explicitly
    /// retried by starting a fresh generation, including flag write-back.
    /// Stopped `authentication` and `certificate` restarts run in single-shot
    /// mode (without an upfront push watcher) so one manual click performs at
    /// most one probe attempt. Other stopped setup/credential failures still
    /// require a connection settings or sign-in change.
    pub(crate) fn refresh(&self, account_id: &str) -> bool {
        self.shared.sign_ins.allow_now(account_id);
        let stopped_code = self.shared.states.lock().ok().and_then(|states| {
            states
                .get(account_id)
                .and_then(|state| state.failure.as_ref())
                .filter(|failure| !failure.will_retry)
                .map(|failure| failure.code)
        });
        match stopped_code {
            Some(SyncFailureCode::ProviderPolicy) => {
                // Explicit user recovery path. Background signals never restart
                // a stopped worker.
                self.restart_inner(account_id, false, true);
                return true;
            }
            Some(SyncFailureCode::SignInRequired) if self.oauth_grant_still_usable(account_id) => {
                self.restart_inner(account_id, false, true);
                return true;
            }
            Some(SyncFailureCode::Authentication | SyncFailureCode::Certificate) => {
                self.restart_inner(account_id, true, true);
                return true;
            }
            _ => {}
        }
        let running = self.workers.lock().is_ok_and(|workers| {
            workers
                .get(account_id)
                .is_some_and(|worker| !worker.is_finished())
        });
        let wake = self
            .wakers
            .lock()
            .ok()
            .and_then(|wakers| wakers.get(account_id).cloned());
        match (running, wake) {
            (true, Some(wake)) => {
                wake.notify_manual_refresh();
                true
            }
            _ => false,
        }
    }

    /// Automation may only wake an existing normal worker. In particular it
    /// cannot invoke the interactive provider-policy or `signInRequired`
    /// recovery in `refresh`.
    pub(crate) fn refresh_for_agent(&self, account_id: &str) -> bool {
        let allowed = self.shared.states.lock().is_ok_and(|states| {
            !states
                .get(account_id)
                .and_then(|state| state.failure.as_ref())
                .is_some_and(|failure| {
                    matches!(
                        failure.code,
                        SyncFailureCode::ProviderPolicy
                            | SyncFailureCode::Authentication
                            | SyncFailureCode::Certificate
                            | SyncFailureCode::SignInRequired
                            | SyncFailureCode::CredentialMissing
                            | SyncFailureCode::CredentialUntrusted
                    )
                })
        });
        if !allowed {
            return false;
        }
        let running = self.workers.lock().is_ok_and(|workers| {
            workers
                .get(account_id)
                .is_some_and(|worker| !worker.is_finished())
        });
        if !running {
            return false;
        }
        let wake = self
            .wakers
            .lock()
            .ok()
            .and_then(|wakers| wakers.get(account_id).cloned());
        if let Some(wake) = wake {
            wake.notify_reconcile_all();
            true
        } else {
            false
        }
    }

    /// Resumes sync after an explicit user connection verification succeeded
    /// for the account's incoming server. Only acts when the account is
    /// already tracked by `SyncManager` and currently stopped or backing off
    /// on a recoverable failure (such as a certificate rotation that has now
    /// completed), so read-only verification never starts sync on untracked
    /// accounts.
    pub(crate) fn recover_after_verified(&self, account_id: &str) -> bool {
        let failure_state = self.shared.states.lock().ok().and_then(|states| {
            states
                .get(account_id)
                .and_then(|state| state.failure.as_ref())
                .map(|failure| (failure.code, failure.will_retry))
        });
        match failure_state {
            Some((
                SyncFailureCode::Certificate
                | SyncFailureCode::Authentication
                | SyncFailureCode::ProviderPolicy
                | SyncFailureCode::SignInRequired,
                false,
            )) => self.refresh(account_id),
            Some((
                SyncFailureCode::Certificate
                | SyncFailureCode::Tls
                | SyncFailureCode::Network
                | SyncFailureCode::Proxy
                | SyncFailureCode::Timeout
                | SyncFailureCode::ServerBusy
                | SyncFailureCode::Authentication,
                true,
            )) => self.refresh(account_id),
            _ => false,
        }
    }

    /// Wakes a running worker for one more round. Unlike `refresh` it never
    /// restarts anything, so a worker stopped by policy or a login failure
    /// stays stopped.
    pub(crate) fn wake(&self, account_id: &str) {
        if let Some(wake) = self
            .wakers
            .lock()
            .ok()
            .and_then(|wakers| wakers.get(account_id).cloned())
        {
            wake.notify();
        }
    }

    /// Requests an on-demand sync of a virtual mirror folder (`\Flagged`,
    /// `\Important`) when the user opens it directly, throttled per folder.
    pub(crate) fn request_folder(&self, account_id: &str, folder_id: &str) -> bool {
        let running = self.workers.lock().is_ok_and(|workers| {
            workers
                .get(account_id)
                .is_some_and(|worker| !worker.is_finished())
        });
        if !running {
            return false;
        }
        let Some(wake) = self
            .wakers
            .lock()
            .ok()
            .and_then(|wakers| wakers.get(account_id).cloned())
        else {
            return false;
        };
        wake.request_folder(folder_id)
    }

    pub(crate) fn set_global_sync_window(&self, window: SyncWindow) {
        self.shared.set_global_sync_window(window);
    }

    pub(crate) fn set_global_sync_interval(&self, interval: SyncInterval) {
        self.shared.set_global_sync_interval(interval);
        self.reconcile_watchers_for_interval(None);
        self.config_rev
            .send_modify(|rev| *rev = rev.saturating_add(1));
    }

    pub(crate) fn on_account_sync_interval_changed(&self, account_id: &str) {
        self.reconcile_watchers_for_interval(Some(account_id));
        self.config_rev
            .send_modify(|rev| *rev = rev.saturating_add(1));
    }

    fn reconcile_watchers_for_interval(&self, only_account: Option<&str>) {
        let targets: Vec<(String, WorkerToken)> = self
            .worker_tokens
            .lock()
            .map(|tokens| {
                tokens
                    .iter()
                    .filter(|(id, _)| only_account.is_none_or(|wanted| wanted == id.as_str()))
                    .map(|(id, token)| (id.clone(), token.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let running_ids: HashSet<String> = self
            .workers
            .lock()
            .map(|workers| {
                workers
                    .iter()
                    .filter(|(_, handle)| !handle.is_finished())
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default();
        for (account_id, token) in targets {
            let effective = self.shared.effective_sync_interval(&account_id);
            let was_manual = self
                .effective_intervals
                .lock()
                .ok()
                .and_then(|mut map| map.insert(account_id.clone(), effective))
                .is_some_and(SyncInterval::is_manual);
            let side_blocked = self.shared.blocks_side_connections(&account_id);
            let worker_alive = running_ids.contains(&account_id) && !side_blocked;
            if worker_alive
                && was_manual
                && !effective.is_manual()
                && let Some(wake) = self
                    .wakers
                    .lock()
                    .ok()
                    .and_then(|map| map.get(&account_id).cloned())
            {
                wake.notify();
            }
            let is_push_capable = !token.is_graph();
            if !is_push_capable {
                continue;
            }
            let health = self
                .watcher_healths
                .lock()
                .ok()
                .and_then(|map| map.get(&account_id).cloned());
            let Some(health) = health else {
                continue;
            };
            if effective.is_manual() {
                let existing = self
                    .watchers
                    .lock()
                    .ok()
                    .and_then(|mut map| map.remove(&account_id));
                if let Some(watcher) = existing {
                    self.stop_watcher(watcher);
                }
                let _ = health.send(IdleHealth::Disabled);
            } else if worker_alive {
                let has_watcher = self.watchers.lock().is_ok_and(|map| {
                    map.get(&account_id)
                        .is_some_and(|(task, _)| !task.is_finished())
                });
                if !has_watcher
                    && let Some(wake) = self
                        .wakers
                        .lock()
                        .ok()
                        .and_then(|map| map.get(&account_id).cloned())
                {
                    let _ = health.send(IdleHealth::Starting);
                    self.start_watcher(&account_id, token, wake, health);
                }
            }
        }
    }

    /// Updates which selectable remote folder the user is actively viewing.
    /// Fast rounds include this folder alongside `INBOX`, and focusing a
    /// folder triggers an immediate throttled fast check for it.
    pub(crate) fn set_focused_folder(&self, target: Option<(String, String)>) -> bool {
        if let Ok(mut focused) = self.shared.focused_folders.lock() {
            focused.clear();
            if let Some((account_id, folder_id)) = &target {
                focused.insert(account_id.clone(), folder_id.clone());
            }
        }
        match target {
            Some((account_id, folder_id)) => self.request_folder(&account_id, &folder_id),
            None => false,
        }
    }

    /// Nudges non-stopped accounts when the host reports network connectivity
    /// has returned: cuts transient retry backoff, reconnects reconnecting
    /// IDLE watchers, and runs an inbox fast check (throttled to 3 s).
    pub(crate) fn notify_network_online(&self) {
        let now = Instant::now();
        {
            let Ok(mut last) = self.last_online_wake.lock() else {
                return;
            };
            if last
                .is_some_and(|prev| now.saturating_duration_since(prev) < ONLINE_RECOVERY_COOLDOWN)
            {
                return;
            }
            *last = Some(now);
        }
        let reconnecting_ids: HashSet<String> = self
            .watcher_healths
            .lock()
            .map(|healths| {
                healths
                    .iter()
                    .filter(|(_, tx)| *tx.borrow() == IdleHealth::Reconnecting)
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default();
        if let Ok(watchers) = self.watchers.lock() {
            for (account_id, (_, control)) in watchers.iter() {
                if reconnecting_ids.contains(account_id) {
                    control.reconnect.notify_one();
                }
            }
        }
        let running_ids: HashSet<String> = self
            .workers
            .lock()
            .map(|workers| {
                workers
                    .iter()
                    .filter(|(_, handle)| !handle.is_finished())
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let cert_recovery_ids: Vec<String> = self
            .shared
            .states
            .lock()
            .map(|states| {
                states
                    .iter()
                    .filter(|(account_id, state)| {
                        !running_ids.contains(account_id.as_str())
                            && state.failure.as_ref().is_some_and(|failure| {
                                !failure.will_retry
                                    && failure.code == SyncFailureCode::Certificate
                                    && failure
                                        .certificate_problem
                                        .is_some_and(|problem| !problem.is_serious())
                            })
                    })
                    .map(|(account_id, _)| account_id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let wake_candidates: Vec<(String, Arc<SyncWake>)> = self
            .wakers
            .lock()
            .map(|wakers| {
                wakers
                    .iter()
                    .filter(|(account_id, _)| running_ids.contains(account_id.as_str()))
                    .map(|(account_id, wake)| (account_id.clone(), wake.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for (account_id, wake) in wake_candidates {
            if !self.shared.effective_sync_interval(&account_id).is_manual() {
                wake.notify_network_online();
            }
        }
        // A network change (such as completing a captive-portal Wi-Fi sign-in
        // or switching networks) can clear a transient certificate rejection.
        // Probe once in single-shot mode without touching manual-sync accounts
        // or serious certificate errors (revoked / bad signature / wrong purpose).
        for account_id in cert_recovery_ids {
            if !self.shared.effective_sync_interval(&account_id).is_manual() {
                self.probe_stopped_certificate_online(&account_id);
            }
        }
    }

    pub(crate) fn set_offline_notifier(&self, notifier: OfflineNotifier) {
        if let Ok(mut slot) = self.shared.offline_notifier.lock() {
            *slot = Some(notifier);
        }
    }

    pub(crate) fn global_sync_window(&self) -> SyncWindow {
        self.shared.global_sync_window()
    }

    pub(crate) fn wake_backfill(&self, account_id: &str) {
        if let Some(wake) = self
            .wakers
            .lock()
            .ok()
            .and_then(|wakers| wakers.get(account_id).cloned())
        {
            wake.notify_backfill();
        }
        if !self.shared.effective_sync_interval(account_id).is_manual() {
            self.probe_stopped_certificate_online(account_id);
        }
    }

    pub(crate) fn emit_backfill_tasks(&self) {
        self.shared.emit_backfill_tasks();
    }

    /// Starts, or restarts with fresh settings, the worker for an account.
    /// An old connection is never reused after the account changes.
    pub(crate) fn restart(&self, account_id: &str) {
        self.shared.sign_ins.allow_now(account_id);
        self.restart_inner(account_id, false, false);
    }

    fn restart_inner(&self, account_id: &str, single_shot_auth: bool, manual_wake: bool) {
        self.restart_with_guard(account_id, single_shot_auth, manual_wake, false);
    }

    fn probe_stopped_certificate_online(&self, account_id: &str) {
        self.restart_with_guard(account_id, true, false, true);
    }

    fn restart_with_guard(
        &self,
        account_id: &str,
        single_shot_auth: bool,
        manual_wake: bool,
        only_if_stopped_non_serious_cert: bool,
    ) {
        let Ok(retired) = self.retired.lock() else {
            return;
        };
        if retired.contains(account_id) {
            return;
        }
        let Ok(mut workers) = self.workers.lock() else {
            return;
        };
        if only_if_stopped_non_serious_cert {
            if workers
                .get(account_id)
                .is_some_and(|worker| !worker.is_finished())
            {
                return;
            }
            let still_stopped_cert = self.shared.states.lock().is_ok_and(|states| {
                states
                    .get(account_id)
                    .and_then(|state| state.failure.as_ref())
                    .is_some_and(|failure| {
                        !failure.will_retry
                            && failure.code == SyncFailureCode::Certificate
                            && failure
                                .certificate_problem
                                .is_some_and(|problem| !problem.is_serious())
                    })
            });
            if !still_stopped_cert {
                return;
            }
        }
        if let Some(worker) = workers.remove(account_id) {
            worker.abort();
        }
        let Some(service) = self.shared.service.upgrade() else {
            return;
        };
        let service = crate::accounts::lock_service(&service);
        let Ok(account) = service.sync_identity(account_id) else {
            return;
        };
        // A backend without a server (the local container) has no round to run
        // and no IDLE connection to watch: only its write-back loop starts, to
        // consume the local deletion queue after the undo window.
        let Ok(capabilities) = service.account_capabilities(account_id) else {
            return;
        };
        // POP3 has its own serial worker and must never enter the IMAP round,
        // the write-back loop or the IDLE watcher: one account may hold only
        // one POP3 connection at a time. It gets no sync state here either.
        if account.backend == crate::accounts::backend::MailBackend::Pop3 {
            return;
        }
        let syncs_with_server = capabilities.supports_sync;
        let effective_interval = account
            .sync_interval
            .unwrap_or_else(|| self.shared.global_sync_interval());
        let auth_policy = if single_shot_auth {
            AuthRetryPolicy::SingleShot
        } else {
            let has_synced_before = service
                .has_remote_folders(account_id, &account.mailbox_source_id)
                .unwrap_or(false);
            AuthRetryPolicy::Bounded { has_synced_before }
        };
        let token = {
            let Ok(mut states) = self.shared.states.lock() else {
                return;
            };
            let generation = states
                .get(account_id)
                .map_or(1, |state| state.generation.saturating_add(1));
            states.insert(
                account_id.to_owned(),
                AccountSyncState {
                    account_id: account_id.to_owned(),
                    mailbox_source_id: Some(account.mailbox_source_id.clone()),
                    generation,
                    sequence: 0,
                    folder_revision: 0,
                    folders: Vec::new(),
                    phase: if syncs_with_server && (manual_wake || !effective_interval.is_manual())
                    {
                        SyncPhase::Syncing
                    } else {
                        SyncPhase::Idle
                    },
                    last_synced_at: None,
                    failure: None,
                    failure_since: None,
                },
            );
            WorkerToken {
                account_id: account_id.to_owned(),
                source: account.mailbox_source_id,
                backend: account.backend,
                revision: account.revision,
                generation,
            }
        };
        if let Ok(mut pending) = self.shared.pending_single_shot_auth.lock() {
            if single_shot_auth && syncs_with_server {
                pending.insert(account_id.to_owned(), token.generation);
            } else {
                pending.remove(account_id);
            }
        }
        drop(service);
        if !syncs_with_server {
            drop(workers);
            self.start_writer(account_id, token, true);
            return;
        }
        let shared = self.shared.clone();
        let wake = Arc::new(SyncWake::default());
        if manual_wake {
            wake.seed_manual_refresh();
        }
        if let Ok(mut wakers) = self.wakers.lock() {
            wakers.insert(account_id.to_owned(), wake.clone());
        }
        let is_push_capable = !token.is_graph();
        // When explicitly retrying a stopped Authentication worker, defer
        // starting the push watcher until round 1 authenticates so one manual
        // refresh never fires two concurrent login attempts.
        let start_idle = is_push_capable && !effective_interval.is_manual() && !single_shot_auth;
        let writer_token = token.clone();
        let watcher_token = token.clone();
        let stored_token = token.clone();
        let watcher_wake = wake.clone();
        let initial_health = if start_idle {
            IdleHealth::Starting
        } else {
            IdleHealth::Disabled
        };
        let (health, health_receiver) = tokio::sync::watch::channel(initial_health);
        let health = Arc::new(health);
        if let Ok(mut tokens) = self.worker_tokens.lock() {
            tokens.insert(account_id.to_owned(), stored_token);
        }
        if let Ok(mut healths) = self.watcher_healths.lock() {
            healths.insert(account_id.to_owned(), health.clone());
        }
        if let Ok(mut intervals) = self.effective_intervals.lock() {
            intervals.insert(account_id.to_owned(), effective_interval);
        }
        // Reconcile push watcher and write-back BEFORE spawning `run_with_options`
        // so round 1's `on_authenticated` / `on_blocked` hooks cannot race with
        // watcher setup or teardown here.
        if start_idle {
            self.start_watcher(account_id, watcher_token, watcher_wake, health.clone());
        } else if let Ok(mut watchers) = self.watchers.lock()
            && let Some(old) = watchers.remove(account_id)
        {
            self.stop_watcher(old);
        }
        self.start_writer(account_id, writer_token, !single_shot_auth);
        let hooks = WorkerHooks::live(
            self.runtime.clone(),
            self.watchers.clone(),
            self.effective_intervals.clone(),
            shared.clone(),
            token.clone(),
            wake.clone(),
            health,
        );
        workers.insert(
            account_id.to_owned(),
            self.runtime.spawn(run_with_options(
                shared,
                token,
                wake,
                self.activity.subscribe(),
                health_receiver,
                self.config_rev.subscribe(),
                auth_policy,
                hooks,
            )),
        );
        drop(workers);
    }

    /// Starts the IDLE watcher next to the sync worker, on the same lifecycle:
    /// whatever restarts or retires the worker does the same to the watcher.
    fn start_watcher(
        &self,
        account_id: &str,
        token: WorkerToken,
        sync_wake: Arc<SyncWake>,
        health: Arc<tokio::sync::watch::Sender<IdleHealth>>,
    ) {
        let Ok(mut watchers) = self.watchers.lock() else {
            return;
        };
        if let Some(old) = watchers.remove(account_id) {
            self.stop_watcher(old);
        }
        let control = Arc::new(IdleControl::default());
        let context = idle::WatchContext {
            health,
            sync_wake,
            control: control.clone(),
            timing: idle::Timing::default(),
            diagnostics: self
                .shared
                .events
                .diagnostics()
                .map(|sink| PushDiagnostics::new(sink, &token)),
        };
        let shared = self.shared.clone();
        let task = if token.is_ews() {
            self.runtime
                .spawn(super::ews_push::run(shared, token, context))
        } else {
            self.runtime.spawn(idle::run(shared, token, context))
        };
        watchers.insert(account_id.to_owned(), (task, control));
    }

    /// Asks a watcher to leave the connection cleanly (DONE, LOGOUT); aborts
    /// it if that takes too long. Returns the handle for callers that wait.
    fn stop_watcher(&self, (task, control): Watcher) -> tokio::task::AbortHandle {
        control.stop.notify_one();
        let handle = task.abort_handle();
        let backstop = task.abort_handle();
        self.runtime.spawn(async move {
            tokio::time::sleep(WATCHER_GRACE).await;
            backstop.abort();
        });
        handle
    }

    /// Called after releasing the service lock: restart takes workers before
    /// service, while body registration takes service before flights.
    pub(crate) fn retire(&self, account_id: &str) {
        let mut retired = self
            .retired
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        retired.insert(account_id.to_owned());
        self.stop_workers(account_id);
    }

    /// Stops an account's workers without retiring the id, for an account that
    /// changed to a backend `SyncManager` does not serve.
    pub(crate) fn stop(&self, account_id: &str) {
        self.stop_workers(account_id);
    }

    fn stop_workers(&self, account_id: &str) {
        // Invalidate active generation state FIRST so concurrent worker hooks
        // (`on_authenticated`, `on_blocked`) cannot spawn or remove watchers
        // after `watchers` is drained below.
        self.shared
            .states
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
        self.shared
            .pending_single_shot_auth
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
        if let Some(worker) = self
            .workers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id)
        {
            worker.abort();
        }
        if let Some((worker, _)) = self
            .writers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id)
        {
            worker.abort();
        }
        self.shared
            .writer_wakers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
        let watcher = self
            .watchers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
        if let Some(watcher) = watcher {
            self.stop_watcher(watcher);
        }
        self.worker_tokens
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
        self.watcher_healths
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
        self.effective_intervals
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
        if let Ok(mut focused) = self.shared.focused_folders.lock() {
            focused.remove(account_id);
        }
        self.wakers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
        self.write_locks
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
    }

    pub(crate) fn states(&self) -> Vec<AccountSyncState> {
        self.shared
            .states
            .lock()
            .map(|states| states.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Whether the account still owns any sync, write-back or IDLE task.
    #[cfg(test)]
    pub(crate) fn has_worker(&self, account_id: &str) -> bool {
        self.workers
            .lock()
            .is_ok_and(|workers| workers.contains_key(account_id))
            || self
                .writers
                .lock()
                .is_ok_and(|writers| writers.contains_key(account_id))
            || self
                .watchers
                .lock()
                .is_ok_and(|watchers| watchers.contains_key(account_id))
    }
}

impl SyncManager {
    /// Stops every sync, write-back and IDLE task; the core is closing. IDLE
    /// watchers get a short grace period to say DONE and LOGOUT. Returns the
    /// stopped tasks so the caller can wait for them to finish.
    pub(crate) fn shutdown(&self) -> Vec<tokio::task::AbortHandle> {
        let mut stopped = Vec::new();
        // Clear active state first so in-flight synchronous hooks cannot spawn
        // an orphaned push watcher after `watchers` is drained below.
        if let Ok(mut states) = self.shared.states.lock() {
            states.clear();
        }
        if let Ok(mut pending) = self.shared.pending_single_shot_auth.lock() {
            pending.clear();
        }
        if let Ok(mut workers) = self.workers.lock() {
            for (_, worker) in workers.drain() {
                worker.abort();
                stopped.push(worker.abort_handle());
            }
        }
        if let Ok(mut writers) = self.writers.lock() {
            for (_, (worker, _)) in writers.drain() {
                worker.abort();
                stopped.push(worker.abort_handle());
            }
        }
        if let Ok(mut wakers) = self.shared.writer_wakers.lock() {
            wakers.clear();
        }
        let watchers: Vec<Watcher> = self
            .watchers
            .lock()
            .map(|mut watchers| watchers.drain().map(|(_, watcher)| watcher).collect())
            .unwrap_or_default();
        for watcher in watchers {
            stopped.push(self.stop_watcher(watcher));
        }
        if let Ok(mut slot) = self.sleep_watch.lock()
            && let Some(ticker) = slot.take()
        {
            ticker.abort();
            stopped.push(ticker.abort_handle());
        }
        stopped
    }
}

impl Drop for SyncManager {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

pub(super) enum Outcome {
    Synced,
    /// All folders attempted; failures remain visible until the next round.
    Partial(SyncFailure),
    /// Retry after backoff.
    Transient(SyncFailure),
    /// Server rejected OAuth while the grant may still be valid; retried up to
    /// `MAX_OAUTH_REJECTION_RETRIES` rounds before stopping as `SignInRequired`.
    OAuthRejected,
    /// Wait for the account to change; retrying cannot help and may lock the account.
    Blocked(SyncFailure),
    /// The account no longer exists.
    Gone,
}

fn resolve_oauth_rejection(outcome: Outcome, oauth_rejections: &mut u32) -> Outcome {
    match outcome {
        Outcome::OAuthRejected if *oauth_rejections < MAX_OAUTH_REJECTION_RETRIES => {
            *oauth_rejections = oauth_rejections.saturating_add(1);
            Outcome::Transient(failure(
                SyncFailureCode::Protocol,
                Some(ImapError::OAuthRejected.to_string()),
                true,
            ))
        }
        Outcome::OAuthRejected => {
            Outcome::Blocked(failure(SyncFailureCode::SignInRequired, None, false))
        }
        other => other,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AuthRetryPolicy {
    /// Normal worker: retry up to `MAX_AUTH_REJECTION_RETRIES` spaced rounds
    /// only if the account has previously synced on its current source.
    Bounded { has_synced_before: bool },
    /// Explicit manual refresh of an already-stopped `Authentication` worker:
    /// run one attempt and stop immediately if rejected again.
    SingleShot,
}

fn resolve_auth_rejection(
    outcome: Outcome,
    ever_synced: bool,
    single_shot: bool,
    auth_rejections: &mut u32,
) -> (Outcome, Option<Duration>) {
    match outcome {
        Outcome::Blocked(mut failure)
            if failure.code == SyncFailureCode::Authentication
                && !single_shot
                && ever_synced
                && (*auth_rejections as usize) < AUTH_RETRY_DELAYS.len() =>
        {
            let delay = AUTH_RETRY_DELAYS[*auth_rejections as usize];
            *auth_rejections = auth_rejections.saturating_add(1);
            failure.will_retry = true;
            (Outcome::Transient(failure), Some(delay))
        }
        other => (other, None),
    }
}

fn resolve_certificate_rejection(
    outcome: Outcome,
    ever_synced: bool,
    single_shot: bool,
    cert_rejections: &mut u32,
) -> (Outcome, Option<Duration>) {
    match outcome {
        Outcome::Blocked(mut failure)
            if failure.code == SyncFailureCode::Certificate
                && !single_shot
                && ever_synced
                && failure
                    .certificate_problem
                    .is_some_and(|problem| !problem.is_serious())
                && (*cert_rejections as usize) < CERT_RETRY_DELAYS.len() =>
        {
            let delay = CERT_RETRY_DELAYS[*cert_rejections as usize];
            *cert_rejections = cert_rejections.saturating_add(1);
            failure.will_retry = true;
            (Outcome::Transient(failure), Some(delay))
        }
        other => (other, None),
    }
}

struct WorkerHooks {
    live: Option<LiveWorkerHooks>,
}

struct LiveWorkerHooks {
    runtime: Handle,
    watchers: Arc<Mutex<HashMap<String, Watcher>>>,
    effective_intervals: Arc<Mutex<HashMap<String, SyncInterval>>>,
    shared: Arc<Shared>,
    token: WorkerToken,
    wake: Arc<SyncWake>,
    health: Arc<tokio::sync::watch::Sender<IdleHealth>>,
}

impl WorkerHooks {
    #[cfg(test)]
    fn noop() -> Self {
        Self { live: None }
    }

    fn live(
        runtime: Handle,
        watchers: Arc<Mutex<HashMap<String, Watcher>>>,
        effective_intervals: Arc<Mutex<HashMap<String, SyncInterval>>>,
        shared: Arc<Shared>,
        token: WorkerToken,
        wake: Arc<SyncWake>,
        health: Arc<tokio::sync::watch::Sender<IdleHealth>>,
    ) -> Self {
        Self {
            live: Some(LiveWorkerHooks {
                runtime,
                watchers,
                effective_intervals,
                shared,
                token,
                wake,
                health,
            }),
        }
    }

    fn is_active(&self) -> bool {
        let Some(live) = &self.live else {
            return false;
        };
        live.shared.states.lock().is_ok_and(|states| {
            states
                .get(&live.token.account_id)
                .is_some_and(|state| Shared::active(state, &live.token))
        })
    }

    fn clear_pending_single_shot(&self) {
        let Some(live) = &self.live else {
            return;
        };
        if let Ok(mut pending) = live.shared.pending_single_shot_auth.lock()
            && pending.get(&live.token.account_id) == Some(&live.token.generation)
        {
            pending.remove(&live.token.account_id);
        }
    }

    /// Revives a stopped/deferred push watcher after a round authenticates, and
    /// nudges write-back when recovering from an authentication failure.
    fn on_authenticated(&self, recovered_from_auth: bool) {
        let Some(live) = &self.live else {
            return;
        };
        self.clear_pending_single_shot();
        if !live.token.is_graph()
            && let Ok(mut watchers) = live.watchers.lock()
        {
            let is_manual = live
                .effective_intervals
                .lock()
                .ok()
                .and_then(|map| map.get(&live.token.account_id).copied())
                .is_some_and(SyncInterval::is_manual);
            let alive = watchers
                .get(&live.token.account_id)
                .is_some_and(|(task, _)| !task.is_finished());
            if !is_manual && !alive && self.is_active() {
                let _ = live.health.send(IdleHealth::Starting);
                let control = Arc::new(IdleControl::default());
                let context = idle::WatchContext {
                    health: live.health.clone(),
                    sync_wake: live.wake.clone(),
                    control: control.clone(),
                    timing: idle::Timing::default(),
                    diagnostics: live
                        .shared
                        .events
                        .diagnostics()
                        .map(|sink| PushDiagnostics::new(sink, &live.token)),
                };
                let task = if live.token.is_ews() {
                    live.runtime.spawn(super::ews_push::run(
                        live.shared.clone(),
                        live.token.clone(),
                        context,
                    ))
                } else {
                    live.runtime
                        .spawn(idle::run(live.shared.clone(), live.token.clone(), context))
                };
                watchers.insert(live.token.account_id.clone(), (task, control));
            }
        }
        if recovered_from_auth && self.is_active() {
            live.shared.wake_writer(&live.token.account_id);
        }
    }

    /// Stops any lingering push watcher when this worker generation stops due
    /// to a blocked failure so IDLE/EWS push does not reconnect in the background.
    fn on_blocked(&self) {
        let Some(live) = &self.live else {
            return;
        };
        self.clear_pending_single_shot();
        let removed = live.watchers.lock().ok().and_then(|mut watchers| {
            // Re-check generation ownership while holding `watchers` so a stale
            // generation can never remove a newer generation's watcher.
            if !self.is_active() {
                return None;
            }
            let _ = live.health.send(IdleHealth::Disabled);
            watchers.remove(&live.token.account_id)
        });
        if let Some((task, control)) = removed {
            control.stop.notify_one();
            let backstop = task.abort_handle();
            live.runtime.spawn(async move {
                tokio::time::sleep(WATCHER_GRACE).await;
                backstop.abort();
            });
        }
    }
}

/// What the worker does after a round: wait the schedule's time, or retry a
/// failure after its own backoff.
enum Pause {
    Cadence,
    Backoff(Duration),
    /// Conservative cooldown between bounded `Authentication` retries: never
    /// shortened by window focus or automatic background wakes.
    AuthBackoff(Duration),
    /// Bounded cooldown between `Certificate` retries: not shortened by window
    /// focus or routine wakes, but wakes immediately on manual refresh or
    /// network-online recovery.
    CertBackoff(Duration),
    /// The server limits sign-ins: until the pause shared by the account's
    /// connections is over.
    SignIns(Arc<SignInGate>),
    /// The server found too many connections open.
    Crowded(Duration),
}

impl Pause {
    /// Whether the server asked for this wait and it is not over yet. Only a
    /// person asking for a refresh cuts it short, not focus or push.
    fn asked_for(&self, waited: Duration) -> bool {
        match self {
            Self::SignIns(gate) => gate.paused(),
            Self::Crowded(wait) => waited < *wait,
            _ => false,
        }
    }
}

/// Folder and listing revisions summed: moves whenever a round changed anything
/// a reader could see, so a round that did not move it was a quiet one.
pub(super) fn revision_total(shared: &Shared, token: &WorkerToken) -> u64 {
    shared.states.lock().map_or(0, |states| {
        states
            .get(&token.account_id)
            .filter(|state| Shared::active(state, token))
            .map_or(0, |state| {
                u64::from(state.folder_revision)
                    + state
                        .folders
                        .iter()
                        .map(|folder| u64::from(folder.data_revision))
                        .sum::<u64>()
            })
    })
}

/// Tells the cadence whether a round that just succeeded found anything: it did
/// when the revision total the readers refetch on has moved since `before`.
pub(super) fn record_round(
    cadence: &mut Cadence,
    shared: &Shared,
    token: &WorkerToken,
    before: u64,
) {
    cadence.record(revision_total(shared, token) != before);
}

#[cfg(test)]
async fn run(
    shared: Arc<Shared>,
    token: WorkerToken,
    wake: Arc<SyncWake>,
    activity: tokio::sync::watch::Receiver<Activity>,
    idle_health: tokio::sync::watch::Receiver<IdleHealth>,
    config_rev: tokio::sync::watch::Receiver<u64>,
) {
    run_with_options(
        shared,
        token,
        wake,
        activity,
        idle_health,
        config_rev,
        AuthRetryPolicy::Bounded {
            has_synced_before: false,
        },
        WorkerHooks::noop(),
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn run_with_options(
    shared: Arc<Shared>,
    token: WorkerToken,
    wake: Arc<SyncWake>,
    mut activity: tokio::sync::watch::Receiver<Activity>,
    mut idle_health: tokio::sync::watch::Receiver<IdleHealth>,
    mut config_rev: tokio::sync::watch::Receiver<u64>,
    auth_policy: AuthRetryPolicy,
    hooks: WorkerHooks,
) {
    let mut failures = 0u32;
    let mut oauth_rejections = 0u32;
    let mut auth_rejections = 0u32;
    let mut cert_rejections = 0u32;
    let mut ever_synced = matches!(
        auth_policy,
        AuthRetryPolicy::Bounded {
            has_synced_before: true
        }
    );
    let mut single_shot_auth = matches!(auth_policy, AuthRetryPolicy::SingleShot);
    let mut last_folder_refresh = None;
    let mut last_full_sweep: Option<Instant> = None;
    let mut memory = messages::FolderMemory::new();
    let mut cadence = Cadence;
    let mut held: Option<HeldSession> = None;
    let sink = shared.events.diagnostics();
    let mut failed_at: Option<Instant> = None;
    loop {
        if shared.policy_blocked(&token) {
            return;
        }
        // Accounts configured for Manual sync stay idle on startup (and never
        // contact the server on their own) until an explicit wake (manual
        // refresh, folder selection, post-send) or an interval change arrives.
        if last_full_sweep.is_none()
            && shared
                .effective_sync_interval(&token.account_id)
                .is_manual()
            && !wake.has_pending_hot_wake()
        {
            shared.update(&token, |state| {
                state.phase = SyncPhase::Idle;
            });
            if !wait_for_next_round(
                &Pause::Cadence,
                &mut cadence,
                &shared,
                &token.account_id,
                &wake,
                &mut activity,
                &mut idle_health,
                &mut config_rev,
            )
            .await
            {
                return;
            }
            continue;
        }
        if wake.take_reset_backoff() {
            failures = 0;
            // The network changed under the connection.
            held = None;
        }
        let _ = wake.take_manual_refresh();
        let reconcile = wake.take_reconcile();
        let requested_folders = wake.take_requested_folders();
        if reconcile.all {
            memory.clear();
        }
        for folder_id in &requested_folders {
            memory.remove(folder_id);
        }
        // Keep a focused on-demand / paused folder included in target resolution
        // across subsequent fast rounds without invalidating its STATUS cache.
        let mut active_requested_folders = requested_folders;
        if let Some(focused) = shared.focused_folder(&token.account_id) {
            active_requested_folders.insert(focused);
        }
        let mut is_full_sweep = last_full_sweep.is_none()
            || reconcile.all
            || folders_due(last_folder_refresh)
            || last_full_sweep.is_some_and(|last| last.elapsed() >= FULL_SWEEP_MIN_INTERVAL);
        let fast_folder_ids = if is_full_sweep {
            None
        } else {
            let id = token.account_id.clone();
            let source = token.source.clone();
            let mut ids = match with_store(&shared, &token, move |service| {
                service.inbox_folder_ids(&id, &source)
            })
            .await
            {
                Ok(ids) => ids,
                Err(SyncError::Stale | SyncError::Closed) => {
                    if let Ok(mut states) = shared.states.lock()
                        && states
                            .get(&token.account_id)
                            .is_some_and(|state| Shared::active(state, &token))
                    {
                        states.remove(&token.account_id);
                    }
                    return;
                }
                Err(_) => HashSet::new(),
            };
            ids.extend(active_requested_folders.iter().cloned());
            if ids.is_empty() {
                is_full_sweep = true;
                None
            } else {
                Some(ids)
            }
        };
        // If a fast round skips a non-target folder that already held a
        // non-isolated account-level Partial failure, snapshot it before
        // `begin_round_for` clears `state.failure` so a successful inbox check
        // does not falsely hide the unresolved failure before the next Full Sweep.
        let prior_partial_failure: Option<(SyncFailure, Option<String>)> =
            fast_folder_ids.as_ref().and_then(|fast_ids| {
                shared.states.lock().ok().and_then(|states| {
                    let state = states
                        .get(&token.account_id)
                        .filter(|state| Shared::active(state, &token))?;
                    let existing_failure = state.failure.clone()?;
                    let skipped_folder_failed = state.folders.iter().any(|folder| {
                        !fast_ids.contains(&folder.folder_id)
                            && folder.phase == FolderSyncPhase::Failed
                    });
                    skipped_folder_failed.then(|| (existing_failure, state.failure_since.clone()))
                })
            });
        shared.begin_round_for(&token, fast_folder_ids.as_ref());
        let before = revision_total(&shared, &token);
        let diagnostics = sink
            .as_ref()
            .map(|sink| RoundDiagnostics::new(sink.clone(), &token));
        if let (Some(log), Some(previous)) = (&diagnostics, failed_at) {
            log.retry(previous.elapsed());
        }
        let raw_outcome = resolve_oauth_rejection(
            sync_once(
                &shared,
                &token,
                &mut last_folder_refresh,
                &mut memory,
                reconcile,
                fast_folder_ids.as_ref(),
                &active_requested_folders,
                diagnostics.as_ref(),
                &mut held,
            )
            .await,
            &mut oauth_rejections,
        );
        let (after_auth, auth_delay) = resolve_auth_rejection(
            raw_outcome,
            ever_synced,
            single_shot_auth,
            &mut auth_rejections,
        );
        let (outcome, cert_delay) = resolve_certificate_rejection(
            after_auth,
            ever_synced,
            single_shot_auth,
            &mut cert_rejections,
        );
        // Notify only after a round that could have stored new headers, so a
        // failing account's retry cadence cannot bypass offline backoff.
        if matches!(outcome, Outcome::Synced | Outcome::Partial(_)) {
            shared.notify_offline(&token.account_id);
        }
        if let Some(log) = &diagnostics {
            match &outcome {
                Outcome::Synced if failed_at.take().is_some() => log.recovered(),
                Outcome::Partial(failure)
                | Outcome::Transient(failure)
                | Outcome::Blocked(failure) => {
                    log.failure(failure);
                    failed_at = Some(Instant::now());
                }
                _ => {}
            }
        }
        let pause = match outcome {
            Outcome::Synced => {
                let recovered_from_auth =
                    auth_rejections > 0 || cert_rejections > 0 || single_shot_auth;
                failures = 0;
                oauth_rejections = 0;
                auth_rejections = 0;
                cert_rejections = 0;
                ever_synced = true;
                single_shot_auth = false;
                if is_full_sweep {
                    last_full_sweep = Some(Instant::now());
                }
                let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                shared.update(&token, |state| {
                    if let Some((prior_failure, prior_since)) = prior_partial_failure.clone()
                        && let Some(fast_ids) = fast_folder_ids.as_ref()
                        && state.folders.iter().any(|folder| {
                            !fast_ids.contains(&folder.folder_id)
                                && folder.phase == FolderSyncPhase::Failed
                        })
                    {
                        state.phase = SyncPhase::Failed;
                        state.failure = Some(prior_failure);
                        state.failure_since = prior_since;
                    } else {
                        state.phase = SyncPhase::Idle;
                        state.last_synced_at = Some(now);
                        state.failure = None;
                        state.failure_since = None;
                    }
                });
                hooks.on_authenticated(recovered_from_auth);
                record_round(&mut cadence, &shared, &token, before);
                Pause::Cadence
            }
            Outcome::Partial(failure) => {
                let recovered_from_auth =
                    auth_rejections > 0 || cert_rejections > 0 || single_shot_auth;
                failures = 0;
                oauth_rejections = 0;
                auth_rejections = 0;
                cert_rejections = 0;
                ever_synced = true;
                single_shot_auth = false;
                if is_full_sweep {
                    last_full_sweep = Some(Instant::now());
                }
                shared.update(&token, |state| {
                    state.phase = SyncPhase::Failed;
                    state.failure = Some(failure);
                    // A folder-scoped refusal is not weather: it starts the clock
                    // too, so a long outage cannot hide behind an early partial.
                    state.failure_since.get_or_insert_with(now_rfc3339);
                });
                hooks.on_authenticated(recovered_from_auth);
                // Something is wrong in one folder: not a quiet mailbox, so no backing off.
                cadence.record(true);
                Pause::Cadence
            }
            Outcome::Transient(failure) => {
                let server_busy = failure.code == SyncFailureCode::ServerBusy;
                shared.update(&token, |state| {
                    state.phase = SyncPhase::Failed;
                    state.failure = Some(failure);
                    // Kept across retries: the host waits for this run of
                    // failures to last long enough to be worth showing.
                    state.failure_since.get_or_insert_with(now_rfc3339);
                });
                if let Some(wait) = auth_delay {
                    Pause::AuthBackoff(wait)
                } else if let Some(wait) = cert_delay {
                    Pause::CertBackoff(wait)
                } else if server_busy {
                    match shared.sign_ins.paused(&token.account_id) {
                        Some(gate) => Pause::SignIns(gate),
                        None => {
                            let wait = crowded_backoff(failures);
                            failures = failures.saturating_add(1);
                            Pause::Crowded(wait)
                        }
                    }
                } else {
                    let wait = backoff(failures);
                    failures = failures.saturating_add(1);
                    Pause::Backoff(wait)
                }
            }
            Outcome::OAuthRejected => {
                unreachable!("resolve_oauth_rejection maps OAuthRejected before matching")
            }
            Outcome::Blocked(failure) => {
                shared.update(&token, |state| {
                    state.phase = SyncPhase::Failed;
                    state.failure = Some(failure);
                });
                hooks.on_blocked();
                return;
            }
            // The account was removed, or the core closed.
            Outcome::Gone => {
                if let Ok(mut states) = shared.states.lock()
                    && states
                        .get(&token.account_id)
                        .is_some_and(|state| Shared::active(state, &token))
                {
                    states.remove(&token.account_id);
                }
                return;
            }
        };
        if matches!(pause, Pause::Cadence) && !wake.has_pending_hot_wake() {
            let before_backfill = revision_total(&shared, &token);
            let turn = backfill::run_budgeted(&shared, &token, &wake, &mut held).await;
            if revision_total(&shared, &token) != before_backfill {
                shared.notify_offline(&token.account_id);
            }
            match turn {
                BackfillTurn::Done => {}
                BackfillTurn::Interrupted => {
                    cadence.reset();
                    continue;
                }
                BackfillTurn::ContinueSoon => {
                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_millis(200)) => {}
                        () = wake.notified() => {}
                    }
                    continue;
                }
            }
        }
        let next_round = match &pause {
            Pause::Cadence => cadence.wait_for(
                *activity.borrow(),
                shared.effective_sync_interval(&token.account_id),
                *idle_health.borrow() == IdleHealth::Live,
            ),
            _ => None,
        };
        let go_on = held::wait_with(
            &mut held,
            next_round.is_some_and(|wait| wait < HOLD_LIMIT),
            shared.sign_ins.current(&token.account_id),
            wait_for_next_round(
                &pause,
                &mut cadence,
                &shared,
                &token.account_id,
                &wake,
                &mut activity,
                &mut idle_health,
                &mut config_rev,
            ),
        )
        .await;
        if !go_on {
            return;
        }
    }
}

/// Sleeps until the next round is due. The deadline is measured from when the
/// round ended and re-derived whenever activity, push health, or the sync
/// interval changes. Coming to the front triggers an immediate fast round
/// (subject to `FRONT_WAKE_MIN_GAP`) unless the account is configured for
/// `SyncInterval::Manual`. Returns false when the manager is gone.
#[allow(clippy::too_many_arguments)]
async fn wait_for_next_round(
    pause: &Pause,
    cadence: &mut Cadence,
    shared: &Shared,
    account_id: &str,
    wake: &SyncWake,
    activity: &mut tokio::sync::watch::Receiver<Activity>,
    idle_health: &mut tokio::sync::watch::Receiver<IdleHealth>,
    config_rev: &mut tokio::sync::watch::Receiver<u64>,
) -> bool {
    let ended = Instant::now();
    let mut health_open = true;
    let mut config_open = true;
    loop {
        let current = *activity.borrow_and_update();
        let idle_live = *idle_health.borrow_and_update() == IdleHealth::Live;
        let _ = *config_rev.borrow_and_update();
        let interval = shared.effective_sync_interval(account_id);
        // A failed round retries on its own backoff whatever the app is doing
        // (unless the user explicitly chose Manual mode, in which case only an
        // explicit refresh or manual action retries).
        let is_auth_backoff = matches!(pause, Pause::AuthBackoff(_));
        let is_cert_backoff = matches!(pause, Pause::CertBackoff(_));
        let is_bounded_backoff = is_auth_backoff || is_cert_backoff;
        // Something asked for while the server wanted this wait is served when
        // it ends, also in Manual mode.
        let retries = !interval.is_manual()
            || (matches!(pause, Pause::SignIns(_) | Pause::Crowded(_))
                && wake.has_pending_hot_wake());
        let wait = match pause {
            Pause::Cadence => cadence.wait_for(current, interval, idle_live),
            Pause::SignIns(_) => None,
            _ if !retries => None,
            Pause::Backoff(wait)
            | Pause::AuthBackoff(wait)
            | Pause::CertBackoff(wait)
            | Pause::Crowded(wait) => Some(*wait),
        };
        tokio::select! {
            () = async {
                match pause {
                    Pause::SignIns(gate) if retries => gate.opened().await,
                    _ => std::future::pending::<()>().await,
                }
            } => return true,
            () = async {
                match wait {
                    Some(duration) => tokio::time::sleep_until(ended + duration).await,
                    None => std::future::pending::<()>().await,
                }
            } => return true,
            () = wake.notified() => {
                if is_auth_backoff && !wake.take_manual_refresh() {
                    continue;
                }
                if is_cert_backoff && !wake.take_manual_refresh() && !wake.has_reset_backoff() {
                    continue;
                }
                if pause.asked_for(ended.elapsed()) && !wake.take_manual_refresh() {
                    continue;
                }
                cadence.reset();
                return true;
            }
            // IDLE coming up or going down changes the poll interval; a lost
            // IDLE must not leave this wait sitting on the long one.
            changed = idle_health.changed(), if health_open => {
                health_open = changed.is_ok();
            }
            // Global or per-account sync interval changed: recompute the wait
            // immediately from `ended` so shortening the interval takes effect right away.
            changed = config_rev.changed(), if config_open => {
                config_open = changed.is_ok();
            }
            changed = activity.changed() => {
                if changed.is_err() {
                    return false;
                }
                if !is_bounded_backoff
                    && !pause.asked_for(ended.elapsed())
                    && current != Activity::Active
                    && *activity.borrow() == Activity::Active
                    && !shared.effective_sync_interval(account_id).is_manual()
                {
                    cadence.reset();
                    // Right away, but not within seconds of the last round; a manual
                    // refresh during that short hold still goes through at once.
                    tokio::select! {
                        () = tokio::time::sleep_until(ended + FRONT_WAKE_MIN_GAP) => {}
                        () = wake.notified() => {}
                    }
                    return true;
                }
            }
        }
    }
}

#[derive(Debug)]
pub(super) enum SyncError {
    Imap(ImapError),
    Storage(AppError),
    Stale,
    Closed,
}

impl From<ImapError> for SyncError {
    fn from(error: ImapError) -> Self {
        Self::Imap(error)
    }
}

impl From<AppError> for SyncError {
    fn from(error: AppError) -> Self {
        Self::Storage(error)
    }
}

/// EWS and Graph both refresh counts on every listing but only publish a
/// folder revision when its visible shape changed. Report move effects even
/// if reading the new set of sync targets subsequently fails.
pub(super) async fn store_proxy_folders(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    records: Vec<folders::FolderRecord>,
    requested_folders: &HashSet<String>,
) -> Result<(Vec<(String, String)>, HashSet<String>, bool), SyncError> {
    let account = token.account_id.clone();
    let source = token.source.clone();
    let requested = requested_folders.clone();
    let (moves, targets) = with_store(shared, token, move |service| {
        let shape = |folders: Vec<crate::mail::Folder>| {
            let mut shape: Vec<_> = folders
                .into_iter()
                .map(|folder| {
                    (
                        folder.id,
                        folder.parent_id,
                        folder.name,
                        folder.role,
                        folder.selectable,
                    )
                })
                .collect();
            shape.sort_by(|a, b| a.0.cmp(&b.0));
            shape
        };
        let before = shape(service.mail_folders(&account)?);
        let moves = service
            .apply_folder_listing(&account, &source, &records)?
            .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
        let targets = (|| -> Result<_, AppError> {
            let listed = before != shape(service.mail_folders(&account)?);
            Ok((
                service.sync_folders_with_requested(&account, &source, &requested)?,
                service.on_demand_mirror_folder_ids(&account, &source)?,
                listed,
            ))
        })();
        Ok((moves, targets))
    })
    .await?;
    shared.folder_moves_done(token, moves);
    Ok(targets?)
}

/// Guard inside the blocking closure, after the service lock is acquired.
/// Aborting an async worker does not cancel already queued spawn_blocking work.
pub(super) async fn with_store<T: Send + 'static>(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    operation: impl FnOnce(&mut AccountService) -> Result<T, AppError> + Send + 'static,
) -> Result<T, SyncError> {
    let service = shared.service.upgrade().ok_or(SyncError::Closed)?;
    let shared = shared.clone();
    let token = token.clone();
    tokio::task::spawn_blocking(move || {
        let mut service = crate::accounts::lock_service(&service);
        let account = service.sync_identity(&token.account_id)?;
        if account.mailbox_source_id != token.source || account.revision != token.revision {
            return Err(SyncError::Stale);
        }
        let states = shared
            .states
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if !states
            .get(&token.account_id)
            .is_some_and(|state| Shared::active(state, &token))
        {
            return Err(SyncError::Stale);
        }
        if states
            .get(&token.account_id)
            .and_then(|state| state.failure.as_ref())
            .is_some_and(|failure| failure.code == SyncFailureCode::ProviderPolicy)
        {
            return Err(SyncError::Imap(ImapError::ProviderPolicy));
        }
        // Keep the generation guard until the short transaction is finished.
        operation(&mut service).map_err(SyncError::Storage)
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::Internal))?
}

pub(super) fn folders_due(last_refresh: Option<Instant>) -> bool {
    last_refresh.is_none_or(|last| last.elapsed() >= FOLDER_REFRESH_INTERVAL)
}

#[allow(clippy::too_many_arguments)]
async fn sync_once(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    last_folder_refresh: &mut Option<Instant>,
    memory: &mut messages::FolderMemory,
    reconcile: Reconcile,
    fast_folder_ids: Option<&HashSet<String>>,
    requested_folders: &HashSet<String>,
    diagnostics: Option<&RoundDiagnostics>,
    held: &mut Option<HeldSession>,
) -> Outcome {
    if token.is_ews() {
        return super::ews::sync_once(
            shared,
            token,
            last_folder_refresh,
            memory,
            reconcile,
            fast_folder_ids,
            requested_folders,
        )
        .await;
    }
    if token.is_graph() {
        return super::graph::sync_once(
            shared,
            token,
            last_folder_refresh,
            memory,
            reconcile,
            fast_folder_ids,
            requested_folders,
        )
        .await;
    }
    let id = token.account_id.clone();
    let plan = match with_store(shared, token, move |service| Ok(service.sync_plan(&id))).await {
        Ok(Ok(plan)) => plan,
        Ok(Err(PlanError::Account(error))) if error.code == ErrorCode::NotFound => {
            return Outcome::Gone;
        }
        Ok(Err(PlanError::CredentialUntrusted)) => {
            return Outcome::Blocked(failure(SyncFailureCode::CredentialUntrusted, None, false));
        }
        Ok(Err(PlanError::CredentialMissing)) => {
            return Outcome::Blocked(failure(SyncFailureCode::CredentialMissing, None, false));
        }
        Ok(Err(PlanError::Account(error))) => return from_sync_error(error.into()),
        Err(error) => return from_sync_error(error),
    };
    if plan.mailbox_source_id != token.source {
        return Outcome::Gone;
    }
    let id = token.account_id.clone();
    let source = token.source.clone();
    let requested = requested_folders.clone();
    let (cached, preserved_cached) = match with_store(shared, token, move |service| {
        Ok((
            service.sync_folders_with_requested(&id, &source, &requested)?,
            service.on_demand_mirror_folder_ids(&id, &source)?,
        ))
    })
    .await
    {
        Ok(pair) => pair,
        Err(error) => return from_sync_error(error),
    };
    apply_reconcile(memory, &cached, reconcile);
    shared.reconcile_targets_with_preserved(token, &cached, &preserved_cached, false);
    if shared.policy_blocked(token) {
        return classify(ImapError::ProviderPolicy);
    }
    let connect = || {
        super::diagnostics::open_session(&plan, ImapLoginChannel::Sync, shared.events.diagnostics())
    };
    let proxy = plan.route.proxy_now(&plan.login.host, plan.login.port);
    let mut session = match held::resume(held, proxy.as_ref()).await {
        Some(session) => session,
        None => match connect().await {
            Ok(session) => session,
            Err(error) => return classify(error),
        },
    };
    let listed = fast_folder_ids.is_none() && folders_due(*last_folder_refresh);
    if listed {
        let result = async {
            let remote = session.mail_folders().await?;
            let records = folders::interpret(&remote);
            let id = token.account_id.clone();
            let source = token.source.clone();
            let moves = with_store(shared, token, move |service| {
                service.apply_folder_listing(&id, &source, &records)
            })
            .await?
            .ok_or(SyncError::Stale)?;
            shared.folder_moves_done(token, moves);
            Ok(())
        }
        .await;
        if let Err(error) = result {
            return from_sync_error(error);
        }
        *last_folder_refresh = Some(Instant::now());
        memory.clear_rejected_examine();
    }
    let id = token.account_id.clone();
    let source = token.source.clone();
    let requested = requested_folders.clone();
    let (all_targets, preserved) = match with_store(shared, token, move |service| {
        Ok((
            service.sync_folders_with_requested(&id, &source, &requested)?,
            service.on_demand_mirror_folder_ids(&id, &source)?,
        ))
    })
    .await
    {
        Ok(pair) => pair,
        Err(error) => return from_sync_error(error),
    };
    memory.retain_targets(&all_targets);
    shared.reconcile_targets_with_preserved(token, &all_targets, &preserved, listed);
    let targets: Vec<_> = match fast_folder_ids {
        Some(fast_ids) => all_targets
            .into_iter()
            .filter(|(folder_id, _)| fast_ids.contains(folder_id))
            .collect(),
        None => all_targets,
    };
    let mut kept = None;
    let outcome = sync_targets_keeping(
        shared,
        token,
        targets,
        session,
        memory,
        diagnostics,
        connect,
        &mut kept,
    )
    .await;
    *held = kept.map(|session| HeldSession::new(session, proxy));
    outcome
}

/// [`sync_targets_keeping`] for a connection that serves one round only.
#[cfg(test)]
async fn sync_targets<F, Fut>(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    targets: Vec<(String, String)>,
    session: Session,
    memory: &mut messages::FolderMemory,
    diagnostics: Option<&RoundDiagnostics>,
    connect: F,
) -> Outcome
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Session, ImapError>>,
{
    let mut kept = None;
    let outcome = sync_targets_keeping(
        shared,
        token,
        targets,
        session,
        memory,
        diagnostics,
        connect,
        &mut kept,
    )
    .await;
    if let Some(session) = kept {
        let _ = session.logout().await;
    }
    outcome
}

/// Each target is attempted once per round. A poisoned session is dropped,
/// then reconnects (with bounded exponential backoff) resume at the next target.
/// Persistent account outages retain that position rather than restarting INBOX.
/// A connection that still works at the end is left in `kept`.
#[allow(clippy::too_many_arguments)]
async fn sync_targets_keeping<F, Fut>(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    targets: Vec<(String, String)>,
    mut session: Session,
    memory: &mut messages::FolderMemory,
    diagnostics: Option<&RoundDiagnostics>,
    mut connect: F,
    kept: &mut Option<Session>,
) -> Outcome
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Session, ImapError>>,
{
    if let Some(log) = diagnostics {
        log.attach(&mut session);
    }
    let mut session = Some(session);
    let mut reconnect_failures = 0u32;
    let mut server_busy = false;
    let mut failed = None;
    let mut isolated_rejection = None;
    let mut any_succeeded = false;
    // A connection that stopped answering is replaced once per round, and the
    // folder that hit it is tried again on the fresh connection. Servers close
    // idle sessions on their own schedule; without this the whole round failed
    // with "protocol error" although the very next attempt succeeded.
    let mut retried_after_reconnect = false;
    let mut identity_disabled = false;
    let has_targets = !targets.is_empty();
    for (folder_id, remote_name) in targets {
        if shared.policy_blocked(token) {
            return classify(ImapError::ProviderPolicy);
        }
        let is_inbox = remote_name.eq_ignore_ascii_case("INBOX");
        if !is_inbox && let Some(cached_failure) = memory.rejected_examine(&folder_id).cloned() {
            shared.folder_update(token, &folder_id, |folder| {
                folder.phase = FolderSyncPhase::Failed;
                folder.failure = Some(cached_failure.clone());
                folder.failure_since.get_or_insert_with(now_rfc3339);
            });
            isolated_rejection.get_or_insert(cached_failure);
            continue;
        }
        let mut attempts = 0u32;
        loop {
            while session.is_none() {
                if shared.policy_blocked(token) {
                    return classify(ImapError::ProviderPolicy);
                }
                let failures = reconnect_failures.saturating_sub(1);
                let waiting = Instant::now();
                match shared.sign_ins.paused(&token.account_id) {
                    Some(gate) if server_busy => gate.opened().await,
                    _ if server_busy => tokio::time::sleep(crowded_backoff(failures)).await,
                    _ => tokio::time::sleep(backoff(failures)).await,
                }
                if shared.policy_blocked(token) {
                    return classify(ImapError::ProviderPolicy);
                }
                if let Some(log) = diagnostics {
                    log.retry(waiting.elapsed());
                }
                match connect().await {
                    Ok(mut connected) => {
                        server_busy = false;
                        if let Some(log) = diagnostics {
                            log.attach(&mut connected);
                        }
                        connected.identity_disabled = identity_disabled;
                        session = Some(connected);
                        shared.update(token, |state| {
                            state.phase = SyncPhase::Syncing;
                            state.failure = failed.clone();
                        });
                    }
                    Err(error) => match classify(error) {
                        Outcome::Transient(failure) => {
                            if let Some(log) = diagnostics {
                                log.failure(&failure);
                            }
                            reconnect_failures = reconnect_failures.saturating_add(1);
                            server_busy = failure.code == SyncFailureCode::ServerBusy;
                            shared.update(token, |state| {
                                state.phase = SyncPhase::Failed;
                                state.failure = Some(failure);
                                state.failure_since.get_or_insert_with(now_rfc3339);
                            });
                        }
                        outcome => return outcome,
                    },
                }
            }
            shared.folder_update(token, &folder_id, |folder| {
                folder.phase = FolderSyncPhase::Syncing;
                folder.failure = None;
            });
            let mut round = messages::FolderRound::default();
            let result = messages::sync_folder(
                shared,
                token,
                &folder_id,
                &remote_name,
                session.as_mut().expect("connected session"),
                memory,
                &mut round,
            )
            .await;
            let changed = round.changed;
            // Stored arrivals are announced even if the round failed afterwards:
            // the cursor already moved past them, so they never come up again.
            shared
                .announce(
                    token,
                    &folder_id,
                    round.stored,
                    round.arrivals,
                    round.rule_effects.notifications,
                )
                .await;
            match result {
                Ok(()) => {
                    any_succeeded = true;
                    reconnect_failures = 0;
                    // The folder is synced; some mails just kept their last known flags.
                    // Say so quietly and without retrying the connection: 2925 answers a
                    // flags fetch with no data, and reconnecting every round would only
                    // annoy it further.
                    let warning = (round.unresolved_flags > 0).then(|| {
                        failure(
                            SyncFailureCode::FlagsIncomplete,
                            Some(format!(
                                "{} mails kept their last known flags",
                                round.unresolved_flags
                            )),
                            true,
                        )
                    });
                    shared.folder_update(token, &folder_id, |folder| {
                        folder.phase = FolderSyncPhase::Idle;
                        folder.last_synced_at = Some(
                            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                        );
                        // Some mails kept their last known flags: a retryable
                        // warning, not a failure of the round.
                        folder.failure = warning.clone();
                        if warning.is_some() {
                            folder.failure_since.get_or_insert_with(now_rfc3339);
                        } else {
                            folder.failure_since = None;
                        }
                        // Readers refetch on a new revision, so it only moves when data did.
                        if changed {
                            folder.data_revision = folder.data_revision.saturating_add(1);
                        }
                    });
                    break;
                }
                Err(SyncError::Imap(error)) => {
                    identity_disabled |= session.as_ref().is_some_and(|s| s.identity_disabled);
                    let is_rejected = matches!(error, ImapError::Rejected);
                    let usable = error.session_usable();
                    // Name the command that failed. A rejection remembers its own
                    // verb; any other unusable answer is remembered by the
                    // session, so the report says which operation broke. Clear
                    // both so a stale verb cannot bleed into a later failure.
                    let rejected_command =
                        session.as_mut().and_then(Session::take_rejected_command);
                    let failed_command = session.as_mut().and_then(Session::take_failed_command);
                    let command = rejected_command.or(failed_command);
                    let outcome = if is_rejected {
                        Outcome::Transient(failure(
                            SyncFailureCode::FolderUnavailable,
                            Some(error.to_string()),
                            true,
                        ))
                    } else {
                        classify(error)
                    };
                    // The connection can no longer be trusted: a server that
                    // closed an idle session answers with something unusable.
                    // Replace the connection and read this folder once more
                    // before reporting a failure, so a hiccup on one folder does
                    // not fail the whole account. Only transient outcomes retry;
                    // a blocked one such as a rejected certificate is reported.
                    if matches!(&outcome, Outcome::Transient(_))
                        && !usable
                        && !is_rejected
                        && attempts == 0
                        && !retried_after_reconnect
                    {
                        session = None;
                        reconnect_failures = reconnect_failures.saturating_add(1);
                        attempts += 1;
                        retried_after_reconnect = true;
                        continue;
                    }
                    if let Some(log) = diagnostics
                        && let Outcome::Transient(failure) | Outcome::Blocked(failure) = &outcome
                        && matches!(
                            failure.code,
                            SyncFailureCode::Protocol | SyncFailureCode::FolderUnavailable
                        )
                    {
                        log.folder_failure(folder_alias(&folder_id), failure.code, command.clone());
                    }
                    let failure = match outcome {
                        Outcome::Transient(failure) => failure,
                        Outcome::Blocked(failure) => {
                            shared.folder_update(token, &folder_id, |folder| {
                                folder.phase = FolderSyncPhase::Failed;
                                folder.failure = Some(failure.clone());
                                folder.failure_since.get_or_insert_with(now_rfc3339);
                                folder.data_revision = folder.data_revision.saturating_add(1);
                            });
                            return Outcome::Blocked(failure);
                        }
                        outcome => return outcome,
                    };
                    shared.folder_update(token, &folder_id, |folder| {
                        folder.phase = FolderSyncPhase::Failed;
                        folder.failure = Some(failure.clone());
                        folder.failure_since.get_or_insert_with(now_rfc3339);
                        folder.data_revision = folder.data_revision.saturating_add(1);
                    });
                    if is_rejected && !is_inbox {
                        if command.as_deref() == Some("EXAMINE") {
                            memory.remember_rejected_examine(folder_id, failure.clone());
                        }
                        isolated_rejection.get_or_insert(failure);
                    } else {
                        failed.get_or_insert(failure);
                    }
                    if !usable {
                        session = None;
                        reconnect_failures = reconnect_failures.saturating_add(1);
                    }
                    break;
                }
                Err(error) => {
                    if let SyncError::Storage(error) = &error {
                        let failure =
                            failure(SyncFailureCode::Storage, Some(error.message.clone()), true);
                        shared.folder_update(token, &folder_id, |folder| {
                            folder.phase = FolderSyncPhase::Failed;
                            folder.failure = Some(failure);
                            folder.data_revision = folder.data_revision.saturating_add(1);
                        });
                    }
                    return from_sync_error(error);
                }
            }
        }
    }
    if let Some(connected) = session.as_mut()
        && let Err(error) = super::move_checks::Reader::Imap(connected)
            .run(shared, token)
            .await
    {
        return from_sync_error(error);
    }
    *kept = session;
    let account_failure = if any_succeeded || !has_targets {
        failed
    } else {
        failed.or(isolated_rejection)
    };
    account_failure.map_or(Outcome::Synced, Outcome::Partial)
}

pub(super) fn from_sync_error(error: SyncError) -> Outcome {
    match error {
        SyncError::Imap(error) => classify(error),
        SyncError::Storage(error) if error.code == ErrorCode::NotFound => Outcome::Gone,
        SyncError::Storage(error) => {
            Outcome::Transient(failure(SyncFailureCode::Storage, Some(error.message), true))
        }
        SyncError::Stale | SyncError::Closed => Outcome::Gone,
    }
}

pub(super) fn classify(error: ImapError) -> Outcome {
    let detail = Some(error.to_string());
    match error {
        ImapError::ProviderPolicy => {
            Outcome::Blocked(failure(SyncFailureCode::ProviderPolicy, None, false))
        }
        ImapError::Authentication(_) => {
            Outcome::Blocked(failure(SyncFailureCode::Authentication, detail, false))
        }
        // The fixed message says everything a person can act on.
        ImapError::SignInRequired => {
            Outcome::Blocked(failure(SyncFailureCode::SignInRequired, None, false))
        }
        ImapError::OAuthRejected => Outcome::OAuthRejected,
        ImapError::ServerBusy => {
            Outcome::Transient(failure(SyncFailureCode::ServerBusy, None, true))
        }
        ImapError::Unsupported(_) => {
            Outcome::Blocked(failure(SyncFailureCode::Unsupported, detail, false))
        }
        ImapError::Net(NetError::Proxy(_)) => {
            Outcome::Transient(failure(SyncFailureCode::Proxy, detail, true))
        }
        ImapError::Net(NetError::Tls(_)) => {
            Outcome::Transient(failure(SyncFailureCode::Tls, detail, true))
        }
        ImapError::Net(NetError::Certificate(details)) => {
            let mut sync_failure = failure(SyncFailureCode::Certificate, None, false);
            sync_failure.certificate_problem = Some(details.problem);
            Outcome::Blocked(sync_failure)
        }
        ImapError::Net(NetError::Connect(_)) => {
            Outcome::Transient(failure(SyncFailureCode::Network, detail, true))
        }
        ImapError::Net(NetError::Timeout) | ImapError::Timeout => {
            Outcome::Transient(failure(SyncFailureCode::Timeout, detail, true))
        }
        ImapError::Protocol(_)
        | ImapError::Mailbox(_)
        | ImapError::Rejected
        | ImapError::AlreadyExists
        | ImapError::TooLarge => {
            Outcome::Transient(failure(SyncFailureCode::Protocol, detail, true))
        }
    }
}

pub(crate) fn failure(
    code: SyncFailureCode,
    detail: Option<String>,
    will_retry: bool,
) -> SyncFailure {
    let message = match code {
        SyncFailureCode::Authentication => "服务器拒绝了登录，请检查用户名和密码或授权码。",
        SyncFailureCode::SignInRequired => "邮箱登录已过期，请在账号设置中重新登录。",
        SyncFailureCode::ServerBusy => "邮箱服务器暂时限制登录，稍后自动重试。",
        SyncFailureCode::ProviderPolicy => "服务商安全策略拒绝访问，请按服务商指引处理后手动重试。",
        SyncFailureCode::CredentialUntrusted => {
            "服务器或登录身份已改变，请在账号设置中重新输入密码。"
        }
        SyncFailureCode::CredentialMissing => "找不到已保存的密码，请在账号设置中重新输入。",
        SyncFailureCode::Network => "无法连接到邮件服务器。",
        SyncFailureCode::Proxy => "无法通过代理连接到邮件服务器。",
        SyncFailureCode::Tls => "无法建立安全连接，请检查网络、代理或服务器加密配置。",
        SyncFailureCode::Certificate => "邮件服务器的证书无法验证，请在账号设置中检查连接。",
        SyncFailureCode::Timeout => "邮件服务器响应超时。",
        SyncFailureCode::Unsupported => "邮件服务器不支持所需的功能。",
        SyncFailureCode::Protocol => "邮件服务器返回了无法识别的响应。",
        SyncFailureCode::FolderUnavailable => "邮件服务器拒绝访问此文件夹。",
        SyncFailureCode::FlagsIncomplete => "部分邮件状态暂未更新。",
        SyncFailureCode::Storage => "无法保存同步结果。",
    };
    SyncFailure {
        code,
        message: message.into(),
        detail,
        certificate_problem: None,
        will_retry,
    }
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct ArrivalCapture {
    pub(super) batches: Mutex<Vec<(crate::NewMail, String, bool)>>,
}

#[cfg(test)]
impl crate::EventSink for ArrivalCapture {
    fn emit(&self, event: &CoreEvent) {
        assert!(
            !matches!(event, CoreEvent::NewMail(_)),
            "duplicate delivery"
        );
    }

    fn on_new_mail(&self, mail: crate::NewMail, evidence: crate::NewMailEvidence<'_>) {
        let verified = mail
            .messages
            .iter()
            .all(|m| evidence.is_verified(&m.email_id));
        self.batches
            .lock()
            .unwrap()
            .push((mail, evidence.mailbox_source_id.to_owned(), verified));
    }
}

#[cfg(test)]
#[path = "messages_tests.rs"]
mod message_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::sync_plan::tests::config;
    use crate::secrets::test_support::MemorySecrets;
    use crate::secrets::{SecretStore, SecretStoreError, SecretValue};
    use futures_util::FutureExt;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tempfile::TempDir;

    #[derive(Default)]
    struct LockableSecrets {
        inner: MemorySecrets,
        locked: AtomicBool,
        reads: AtomicUsize,
    }

    impl SecretStore for LockableSecrets {
        fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            if self.locked.load(Ordering::SeqCst) {
                Err(SecretStoreError::Locked)
            } else {
                self.inner.get(key)
            }
        }

        fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
            self.inner.set(key, value)
        }

        fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
            self.inner.delete(key)
        }
    }

    #[tokio::test]
    async fn local_container_starts_only_a_write_back_loop() {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let folder = service.create_local_folder("Local", None).unwrap();
        let account_id = folder.account_id.clone();
        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );
        manager.restart(&account_id);
        // No server, no sync round and no IDLE watcher; the write-back loop is
        // what turns due local deletions into Trash moves and tombstones.
        assert_eq!(manager.writers.lock().unwrap().len(), 1);
        assert!(manager.workers.lock().unwrap().is_empty());
        assert!(manager.watchers.lock().unwrap().is_empty());
        let states = manager.states();
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].phase, SyncPhase::Idle);
        assert_eq!(states[0].mailbox_source_id.as_deref(), Some("local"));
        manager.retire(&account_id);
    }

    #[tokio::test]
    async fn retired_account_rejects_delayed_sync_and_writeback_starts() {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": config(json!({"kind": "direct"}))
                }))
                .unwrap(),
            )
            .unwrap();
        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );
        manager.restart(&account.id);
        assert_eq!(manager.states().len(), 1);
        assert_eq!(manager.writers.lock().unwrap().len(), 1);
        manager.retire(&account.id);
        manager.restart(&account.id);
        manager.changes_waiting(&account.id);
        assert!(!manager.refresh(&account.id));
        assert!(manager.states().is_empty());
        assert!(manager.workers.lock().unwrap().is_empty());
        assert!(manager.writers.lock().unwrap().is_empty());
        assert!(manager.wakers.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn provider_policy_only_explicit_refresh_restarts_and_old_results_cannot_reblock() {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = service.create(serde_json::from_value(json!({
            "requestId": uuid::Uuid::new_v4().to_string(), "config": config(json!({"kind":"direct"}))
        })).unwrap()).unwrap();
        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );
        manager.restart(&account.id);
        // No task is polled on this current-thread runtime: use its actual
        // generation and real wake signals without making network connections.
        let state = manager.states().pop().unwrap();
        let old = WorkerToken {
            account_id: account.id.clone(),
            source: account.mailbox_source_id.clone(),
            backend: crate::accounts::backend::MailBackend::ImapSmtp,
            revision: account.revision,
            generation: state.generation,
        };
        let sync_signal = manager.wakers.lock().unwrap()[&account.id].clone();
        let _ = sync_signal.notified().now_or_never();
        assert!(manager.refresh_for_agent(&account.id));
        assert!(sync_signal.notified().now_or_never().is_some());
        assert_eq!(
            sync_signal.take_reconcile(),
            Reconcile {
                all: true,
                inbox: false,
            }
        );
        assert_eq!(manager.states().pop().unwrap().generation, old.generation);
        manager.shared.block_policy(&old);
        let signal = manager.writers.lock().unwrap()[&account.id].1.clone();
        assert!(signal.notified().now_or_never().is_some()); // drain initial round
        manager.changes_waiting(&account.id);
        assert!(signal.notified().now_or_never().is_none());
        manager.set_activity(Activity::Background);
        manager.set_activity(Activity::Active);
        manager.shared.update(&old, |state| {
            state.phase = SyncPhase::Idle;
            state.failure = None;
        });
        assert!(manager.shared.policy_blocked(&old));
        let failed = manager.states().pop().unwrap();
        assert_eq!(failed.phase, SyncPhase::Failed);
        assert!(!failed.failure.unwrap().will_retry);
        manager.workers.lock().unwrap()[&account.id].abort();
        let wake = Arc::new(SyncWake::default());
        let (_config_rev_tx, config_rev) = tokio::sync::watch::channel(0u64);
        super::run(
            manager.shared.clone(),
            old.clone(),
            wake,
            manager.activity.subscribe(),
            IdleHealth::watch_closed(),
            config_rev,
        )
        .await;
        assert!(manager.shared.policy_blocked(&old));

        // An agent request never takes the interactive recovery path or
        // creates a new generation, even when repeated.
        for _ in 0..3 {
            assert!(!manager.refresh_for_agent(&account.id));
            assert_eq!(manager.states().pop().unwrap().generation, old.generation);
            assert!(manager.shared.policy_blocked(&old));
        }

        assert!(manager.refresh(&account.id));
        let current = manager.states().pop().unwrap();
        assert!(current.generation > old.generation);
        assert!(current.failure.is_none());
        manager.shared.block_policy(&old);
        assert!(
            manager.states().pop().unwrap().failure.is_none(),
            "late old policy cannot stop a new generation"
        );
        manager.shared.block_policy(&WorkerToken {
            generation: current.generation,
            ..old.clone()
        });
        manager.restart(&account.id); // connection-update recovery uses this same path
        assert!(manager.states().pop().unwrap().failure.is_none());
        manager.shared.block_policy(&old);
        assert!(manager.states().pop().unwrap().failure.is_none());
        manager.shutdown();
    }

    #[tokio::test]
    async fn worker_identity_guards_do_not_read_credentials() {
        let directory = TempDir::new().unwrap();
        let secrets = Arc::new(LockableSecrets::default());
        let mut service = AccountService::open(directory.path(), secrets.clone()).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": config(json!({"kind": "direct"}))
                }))
                .unwrap(),
            )
            .unwrap();
        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );
        secrets.reads.store(0, Ordering::SeqCst);
        secrets.locked.store(true, Ordering::SeqCst);

        manager.restart(&account.id);
        assert_eq!(secrets.reads.load(Ordering::SeqCst), 0);
        let state = manager
            .states()
            .pop()
            .expect("worker created from metadata");
        // On this current-thread runtime none of the background tasks have been polled.
        // Abort all three before yielding so background credential/network work cannot
        // affect the identity guard assertions below.
        let worker = manager.workers.lock().unwrap().remove(&account.id).unwrap();
        let (writer, _) = manager.writers.lock().unwrap().remove(&account.id).unwrap();
        let (watcher, _) = manager
            .watchers
            .lock()
            .unwrap()
            .remove(&account.id)
            .unwrap();
        let tasks = [worker, writer, watcher];
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            assert!(task.await.unwrap_err().is_cancelled());
        }
        let token = WorkerToken {
            account_id: account.id.clone(),
            source: account.mailbox_source_id.clone(),
            backend: crate::accounts::backend::MailBackend::ImapSmtp,
            revision: account.revision,
            generation: state.generation,
        };
        let id = account.id;
        let source = account.mailbox_source_id;
        let folders = with_store(&manager.shared, &token, move |service| {
            service.sync_folders(&id, &source)
        })
        .await
        .unwrap();
        assert!(folders.is_empty());
        assert_eq!(secrets.reads.load(Ordering::SeqCst), 0);

        manager
            .shared
            .states
            .lock()
            .unwrap()
            .get_mut(&token.account_id)
            .unwrap()
            .generation += 1;
        assert!(matches!(
            with_store(&manager.shared, &token, |_| Ok(())).await,
            Err(SyncError::Stale)
        ));
        assert_eq!(secrets.reads.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn inbox_ticks_do_not_repeat_folder_listing_until_ten_minutes() {
        assert!(folders_due(None));
        let refreshed = Instant::now();
        let step = Duration::from_secs(60);
        for _ in 0..9 {
            tokio::time::advance(step).await;
            assert!(!folders_due(Some(refreshed)));
        }
        tokio::time::advance(step).await;
        assert!(folders_due(Some(refreshed)));
    }

    /// Runs `wait_for_next_round` on a paused clock. `Instant` jumps forward as the
    /// runtime idles, so a multi-minute wait costs no real time.
    struct Waiting {
        done: tokio::task::JoinHandle<bool>,
        started: Instant,
        activity: tokio::sync::watch::Sender<Activity>,
        wake: Arc<SyncWake>,
        health: tokio::sync::watch::Sender<IdleHealth>,
        shared: Arc<Shared>,
        config_rev: tokio::sync::watch::Sender<u64>,
    }

    impl Waiting {
        fn start(pause: Pause, cadence: Cadence, activity: Activity) -> Self {
            Self::start_with(
                pause,
                cadence,
                activity,
                IdleHealth::Starting,
                SyncInterval::Minute1,
            )
        }

        fn start_with_idle(
            pause: Pause,
            cadence: Cadence,
            activity: Activity,
            idle: IdleHealth,
        ) -> Self {
            Self::start_with(pause, cadence, activity, idle, SyncInterval::Minute1)
        }

        fn start_with(
            pause: Pause,
            mut cadence: Cadence,
            activity: Activity,
            idle: IdleHealth,
            interval: SyncInterval,
        ) -> Self {
            let (sender, mut receiver) = tokio::sync::watch::channel(activity);
            let (health, mut health_receiver) = tokio::sync::watch::channel(idle);
            let (config_rev, mut config_receiver) = tokio::sync::watch::channel(0u64);
            let shared = Arc::new(Shared {
                service: Weak::new(),
                states: Mutex::new(HashMap::new()),
                global_sync_window: Mutex::new(SyncWindow::Days30),
                global_sync_interval: Mutex::new(interval),
                focused_folders: Mutex::new(HashMap::new()),
                offline_notifier: Mutex::new(None),
                maintenance: None,
                readers: None,
                bodies: Weak::new(),
                writer_wakers: Mutex::new(HashMap::new()),
                pending_single_shot_auth: Mutex::new(HashMap::new()),
                sign_ins: Arc::default(),
                events: Arc::new(|_: &CoreEvent| {}),
            });
            let wake = Arc::new(SyncWake::default());
            let task_wake = wake.clone();
            let task_shared = shared.clone();
            let started = Instant::now();
            let done = tokio::spawn(async move {
                wait_for_next_round(
                    &pause,
                    &mut cadence,
                    &task_shared,
                    "acc-wait-test",
                    &task_wake,
                    &mut receiver,
                    &mut health_receiver,
                    &mut config_receiver,
                )
                .await
            });
            Self {
                done,
                started,
                activity: sender,
                wake,
                health,
                shared,
                config_rev,
            }
        }

        /// How long the wait lasted, or `None` if it is still going after `limit`.
        async fn finished_within(&mut self, limit: Duration) -> Option<Duration> {
            tokio::time::timeout(limit, &mut self.done)
                .await
                .ok()
                .map(|result| {
                    assert!(result.unwrap());
                    self.started.elapsed()
                })
        }
    }

    fn quiet_cadence(rounds: u32) -> Cadence {
        let mut cadence = Cadence;
        for _ in 0..rounds {
            cadence.record(false);
        }
        cadence
    }

    #[tokio::test(start_paused = true)]
    async fn in_front_the_next_round_comes_after_twenty_seconds() {
        let mut waiting = Waiting::start(Pause::Cadence, Cadence, Activity::Active);
        let waited = waiting.finished_within(Duration::from_secs(60)).await;
        assert_eq!(waited, Some(Duration::from_secs(20)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_wait_the_server_asked_for_is_only_cut_short_by_a_person() {
        fn sign_ins() -> Pause {
            let gate = Arc::new(SignInGate::default());
            gate.refuse();
            Pause::SignIns(gate)
        }
        let crowded = || Pause::Crowded(Duration::from_secs(22));
        for pause in [sign_ins(), crowded()] {
            let mut waiting = Waiting::start(pause, Cadence, Activity::Background);
            tokio::time::sleep(Duration::from_secs(5)).await;
            waiting.activity.send(Activity::Active).unwrap();
            waiting.wake.notify_reconcile_inbox();
            tokio::time::sleep(Duration::from_secs(5)).await;
            waiting.wake.notify_network_online();
            let waited = waiting.finished_within(Duration::from_secs(60)).await;
            let waited = waited.expect("the wait ends by itself");
            assert!(
                (Duration::from_secs(20)..=Duration::from_secs(25)).contains(&waited),
                "{waited:?}"
            );
        }
        for pause in [sign_ins(), crowded()] {
            let mut waiting = Waiting::start(pause, Cadence, Activity::Active);
            tokio::time::sleep(Duration::from_secs(5)).await;
            waiting.wake.notify_manual_refresh();
            let waited = waiting.finished_within(Duration::from_secs(60)).await;
            assert_eq!(waited, Some(Duration::from_secs(5)));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn in_manual_mode_only_a_request_is_retried_after_the_server_asked_to_wait() {
        let gate = Arc::new(SignInGate::default());
        gate.refuse();
        for pause in [
            Pause::SignIns(gate),
            Pause::Crowded(Duration::from_secs(22)),
        ] {
            let mut waiting = Waiting::start_with(
                pause,
                Cadence,
                Activity::Active,
                IdleHealth::Starting,
                SyncInterval::Manual,
            );
            let hour = Duration::from_secs(60 * 60);
            assert_eq!(waiting.finished_within(hour).await, None);
            // Long over: opening a folder is served right away.
            assert!(waiting.wake.request_folder("folder"));
            assert_eq!(waiting.finished_within(hour).await, Some(hour));

            let gate = Arc::new(SignInGate::default());
            gate.refuse();
            let mut waiting = Waiting::start_with(
                Pause::SignIns(gate),
                Cadence,
                Activity::Active,
                IdleHealth::Starting,
                SyncInterval::Manual,
            );
            tokio::time::sleep(Duration::from_secs(5)).await;
            assert!(waiting.wake.request_folder("folder"));
            let waited = waiting.finished_within(hour).await.expect("served later");
            assert!(waited >= Duration::from_secs(20), "{waited:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn with_live_idle_the_front_polls_every_sixty_seconds() {
        let mut waiting =
            Waiting::start_with_idle(Pause::Cadence, Cadence, Activity::Active, IdleHealth::Live);
        let waited = waiting.finished_within(Duration::from_secs(120)).await;
        assert_eq!(waited, Some(Duration::from_secs(60)));
    }

    #[tokio::test(start_paused = true)]
    async fn losing_idle_shortens_the_wait_that_is_already_running() {
        let mut waiting =
            Waiting::start_with_idle(Pause::Cadence, Cadence, Activity::Active, IdleHealth::Live);
        tokio::time::sleep(Duration::from_secs(10)).await;
        waiting.health.send(IdleHealth::Reconnecting).unwrap();
        // The deadline counts from the end of the round: 20 s in all, not 60 s.
        let waited = waiting.finished_within(Duration::from_secs(60)).await;
        assert_eq!(waited, Some(Duration::from_secs(20)));
    }

    #[tokio::test(start_paused = true)]
    async fn any_state_but_live_keeps_the_plain_polling_rhythm() {
        for health in [
            IdleHealth::Starting,
            IdleHealth::Reconnecting,
            IdleHealth::Unsupported,
            IdleHealth::Disabled,
        ] {
            let mut waiting =
                Waiting::start_with_idle(Pause::Cadence, Cadence, Activity::Active, health);
            let waited = waiting.finished_within(Duration::from_secs(60)).await;
            assert_eq!(waited, Some(Duration::from_secs(20)), "{health:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_watcher_that_ended_does_not_stop_the_wait_from_finishing() {
        let mut waiting = Waiting::start_with_idle(
            Pause::Cadence,
            Cadence,
            Activity::Active,
            IdleHealth::Disabled,
        );
        // Dropping the sender is what a watcher that ended for good looks like.
        let (placeholder, _) = tokio::sync::watch::channel(IdleHealth::Disabled);
        drop(std::mem::replace(&mut waiting.health, placeholder));
        let waited = waiting.finished_within(Duration::from_secs(60)).await;
        assert_eq!(waited, Some(Duration::from_secs(20)));
    }

    #[tokio::test(start_paused = true)]
    async fn going_to_the_background_uses_the_configured_interval() {
        let mut waiting = Waiting::start(Pause::Cadence, Cadence, Activity::Active);
        tokio::time::sleep(Duration::from_secs(10)).await;
        waiting.activity.send(Activity::Background).unwrap();
        // The deadline counts from the end of the round: 60 s (Minute1), not 10 s + 60 s and not 20 s.
        assert!(
            waiting
                .finished_within(Duration::from_secs(45))
                .await
                .is_none()
        );
        let waited = waiting.finished_within(Duration::from_secs(30)).await;
        assert_eq!(waited, Some(Duration::from_secs(60)));
    }

    #[tokio::test(start_paused = true)]
    async fn quiet_background_keeps_steady_configured_interval() {
        for (interval, expected) in [
            (SyncInterval::Seconds30, 30),
            (SyncInterval::Minute1, 60),
            (SyncInterval::Minutes3, 180),
            (SyncInterval::Minutes5, 300),
            (SyncInterval::Minutes15, 900),
        ] {
            let mut waiting = Waiting::start_with(
                Pause::Cadence,
                quiet_cadence(30),
                Activity::Background,
                IdleHealth::Starting,
                interval,
            );
            let waited = waiting.finished_within(Duration::from_secs(1000)).await;
            assert_eq!(waited, Some(Duration::from_secs(expected)), "{interval:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn out_of_sight_it_keeps_checking_so_mail_behind_a_locked_screen_is_found() {
        // A locked screen is background, not a pause: the round still comes on the
        // configured interval, letting a new-mail notification reach the user promptly.
        let mut waiting = Waiting::start(Pause::Cadence, Cadence, Activity::Active);
        tokio::time::sleep(Duration::from_secs(5)).await;
        waiting.activity.send(Activity::Background).unwrap();
        let waited = waiting.finished_within(Duration::from_secs(120)).await;
        assert_eq!(waited, Some(Duration::from_secs(60)));
    }

    #[tokio::test(start_paused = true)]
    async fn coming_to_the_front_starts_a_round_at_once_instead_of_waiting_out_the_background() {
        // Back after 12 seconds of a background wait: no further delay.
        let mut waiting = Waiting::start(Pause::Cadence, quiet_cadence(30), Activity::Background);
        tokio::time::sleep(Duration::from_secs(12)).await;
        waiting.activity.send(Activity::Active).unwrap();
        let waited = waiting.finished_within(Duration::from_secs(1)).await;
        assert_eq!(waited, Some(Duration::from_secs(12)));
    }

    #[tokio::test(start_paused = true)]
    async fn flicking_back_to_the_front_right_after_a_round_waits_for_the_minimum_gap() {
        let mut waiting = Waiting::start(Pause::Cadence, quiet_cadence(30), Activity::Background);
        tokio::time::sleep(Duration::from_secs(1)).await;
        waiting.activity.send(Activity::Active).unwrap();
        assert!(
            waiting
                .finished_within(Duration::from_secs(1))
                .await
                .is_none()
        );
        let waited = waiting.finished_within(Duration::from_secs(5)).await;
        assert_eq!(waited, Some(FRONT_WAKE_MIN_GAP));
    }

    #[tokio::test(start_paused = true)]
    async fn a_manual_refresh_during_that_short_hold_is_not_delayed() {
        let mut waiting = Waiting::start(Pause::Cadence, quiet_cadence(30), Activity::Background);
        tokio::time::sleep(Duration::from_secs(1)).await;
        waiting.activity.send(Activity::Active).unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        waiting.wake.notify_reconcile_all();
        let waited = waiting.finished_within(Duration::from_millis(200)).await;
        assert_eq!(waited, Some(Duration::from_millis(1500)));
    }

    #[tokio::test(start_paused = true)]
    async fn manual_mode_does_not_fire_on_timer_or_foreground_return_until_explicit_wake_or_interval_change()
     {
        let mut waiting = Waiting::start_with(
            Pause::Cadence,
            Cadence,
            Activity::Background,
            IdleHealth::Starting,
            SyncInterval::Manual,
        );
        tokio::time::sleep(Duration::from_secs(600)).await;
        waiting.activity.send(Activity::Active).unwrap();
        assert!(
            waiting
                .finished_within(Duration::from_secs(600))
                .await
                .is_none()
        );
        // Switching out of Manual wakes the wait immediately (past the new deadline).
        *waiting.shared.global_sync_interval.lock().unwrap() = SyncInterval::Minute1;
        let _ = waiting.config_rev.send(1);
        let waited = waiting.finished_within(Duration::from_secs(1)).await;
        assert!(waited.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_manual_refresh_ends_the_wait_in_any_state() {
        for activity in [Activity::Active, Activity::Background] {
            let mut waiting = Waiting::start(Pause::Cadence, quiet_cadence(30), activity);
            tokio::time::sleep(Duration::from_secs(1)).await;
            waiting.wake.notify_reconcile_all();
            let waited = waiting.finished_within(Duration::from_secs(1)).await;
            assert_eq!(waited, Some(Duration::from_secs(1)), "{activity:?}");
        }
    }

    #[tokio::test]
    async fn refresh_marks_full_reconcile_while_plain_wake_does_not() {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": config(json!({"kind": "direct"}))
                }))
                .unwrap(),
            )
            .unwrap();
        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );
        manager.restart(&account.id);
        let signal = manager.wakers.lock().unwrap()[&account.id].clone();
        let _ = signal.notified().now_or_never();
        let _ = signal.take_reconcile();

        manager.wake(&account.id);
        assert!(signal.notified().now_or_never().is_some());
        assert_eq!(signal.take_reconcile(), Reconcile::default());

        assert!(manager.refresh(&account.id));
        assert!(signal.notified().now_or_never().is_some());
        assert_eq!(
            signal.take_reconcile(),
            Reconcile {
                all: true,
                inbox: false,
            }
        );
        assert_eq!(
            signal.take_reconcile(),
            Reconcile::default(),
            "taking the flag clears it for subsequent ordinary polls"
        );
        manager.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_round_keeps_its_own_backoff_whatever_the_app_is_doing() {
        for activity in [Activity::Active, Activity::Background] {
            let mut waiting = Waiting::start(
                Pause::Backoff(Duration::from_secs(40)),
                quiet_cadence(30),
                activity,
            );
            let waited = waiting.finished_within(Duration::from_secs(900)).await;
            assert_eq!(waited, Some(Duration::from_secs(40)), "{activity:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_worker_stops_when_the_manager_is_gone() {
        let waiting = Waiting::start(Pause::Cadence, Cadence, Activity::Background);
        let Waiting { done, activity, .. } = {
            tokio::time::sleep(Duration::from_secs(1)).await;
            waiting.activity.send(Activity::Background).ok();
            waiting
        };
        drop(activity);
        assert!(!done.await.unwrap(), "no sender left: the worker must stop");
    }

    #[test]
    fn login_and_setup_problems_wait_for_the_user_instead_of_retrying() {
        for error in [
            ImapError::Authentication("NO".into()),
            ImapError::SignInRequired,
            ImapError::ProviderPolicy,
            ImapError::Unsupported("STARTTLS".into()),
        ] {
            assert!(matches!(
                classify(error),
                Outcome::Blocked(SyncFailure {
                    will_retry: false,
                    ..
                })
            ));
        }
        assert!(matches!(
            classify(ImapError::OAuthRejected),
            Outcome::OAuthRejected
        ));
        for error in [
            ImapError::Net(NetError::Connect("refused".into())),
            ImapError::Net(NetError::Proxy("refused".into())),
            ImapError::Net(NetError::Tls("bad certificate".into())),
            ImapError::Timeout,
        ] {
            assert!(matches!(
                classify(error),
                Outcome::Transient(SyncFailure {
                    will_retry: true,
                    ..
                })
            ));
        }
    }

    #[test]
    fn auth_rejection_retries_twice_only_when_previously_synced_and_never_in_single_shot() {
        let auth_blocked =
            || Outcome::Blocked(failure(SyncFailureCode::Authentication, None, false));

        // 1. Never-synced account stops immediately on first auth failure.
        let mut retries = 0;
        let (outcome, delay) = resolve_auth_rejection(auth_blocked(), false, false, &mut retries);
        assert_eq!(retries, 0);
        assert!(delay.is_none());
        assert!(matches!(
            outcome,
            Outcome::Blocked(SyncFailure {
                code: SyncFailureCode::Authentication,
                will_retry: false,
                ..
            })
        ));

        // 2. Single-shot manual retry stops immediately on failure.
        let mut retries = 0;
        let (outcome, delay) = resolve_auth_rejection(auth_blocked(), true, true, &mut retries);
        assert_eq!(retries, 0);
        assert!(delay.is_none());
        assert!(matches!(
            outcome,
            Outcome::Blocked(SyncFailure {
                code: SyncFailureCode::Authentication,
                will_retry: false,
                ..
            })
        ));

        // 3. Previously-synced account retries twice (30s, 120s), then blocks on attempt 3.
        let mut retries = 0;
        for expected_delay in AUTH_RETRY_DELAYS {
            let (outcome, delay) =
                resolve_auth_rejection(auth_blocked(), true, false, &mut retries);
            assert_eq!(delay, Some(expected_delay));
            assert!(matches!(
                outcome,
                Outcome::Transient(SyncFailure {
                    code: SyncFailureCode::Authentication,
                    will_retry: true,
                    ..
                })
            ));
        }
        assert_eq!(retries, MAX_AUTH_REJECTION_RETRIES);
        let (escalated, delay) = resolve_auth_rejection(auth_blocked(), true, false, &mut retries);
        assert!(delay.is_none());
        assert!(matches!(
            escalated,
            Outcome::Blocked(SyncFailure {
                code: SyncFailureCode::Authentication,
                will_retry: false,
                ..
            })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn refresh_restarts_stopped_authentication_for_user_without_upfront_watcher_and_blocks_agent()
     {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": config(json!({"kind": "direct"}))
                }))
                .unwrap(),
            )
            .unwrap();
        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );
        manager.restart(&account.id);
        let old_gen = manager.states().pop().unwrap().generation;
        let worker = manager.workers.lock().unwrap().remove(&account.id);
        if let Some(worker) = worker {
            worker.abort();
            let _ = worker.await;
        }
        let watcher = manager.watchers.lock().unwrap().remove(&account.id);
        if let Some(watcher) = watcher {
            let _ = manager.stop_watcher(watcher);
        }
        {
            let mut states = manager.shared.states.lock().unwrap();
            let state = states.get_mut(&account.id).unwrap();
            state.phase = SyncPhase::Failed;
            state.failure = Some(failure(SyncFailureCode::Authentication, None, false));
        }

        // Background and agent signals (including local flag changes) must never
        // revive a stopped Authentication worker or wake write-back.
        let old_writer_signal = manager.writers.lock().unwrap()[&account.id].1.clone();
        let _ = old_writer_signal.notified().now_or_never();
        assert!(!manager.refresh_for_agent(&account.id));
        manager.wake(&account.id);
        manager.changes_waiting(&account.id);
        assert!(old_writer_signal.notified().now_or_never().is_none());
        manager.notify_network_online();
        manager.set_activity(Activity::Background);
        manager.set_activity(Activity::Active);
        assert_eq!(manager.states().pop().unwrap().generation, old_gen);
        assert!(!manager.watchers.lock().unwrap().contains_key(&account.id));

        // Explicit user refresh restarts into a new generation without an upfront
        // push watcher, without waking write-back, and without a leftover Notify permit.
        assert!(manager.refresh(&account.id));
        let restarted = manager.states().pop().unwrap();
        assert!(restarted.generation > old_gen);
        assert_eq!(restarted.phase, SyncPhase::Syncing);
        assert!(restarted.failure.is_none());
        assert!(
            !manager.watchers.lock().unwrap().contains_key(&account.id),
            "single-shot auth recovery must defer push watcher until round 1 authenticates"
        );
        let new_writer_signal = manager.writers.lock().unwrap()[&account.id].1.clone();
        assert!(
            new_writer_signal.notified().now_or_never().is_none(),
            "single-shot auth recovery must not start write-back before round 1 authenticates"
        );
        manager.changes_waiting(&account.id);
        assert!(
            new_writer_signal.notified().now_or_never().is_none(),
            "local changes during in-flight single-shot auth recovery must not wake write-back"
        );
        let new_wake = manager.wakers.lock().unwrap()[&account.id].clone();
        assert!(new_wake.has_pending_hot_wake());
        assert!(
            new_wake.notified().now_or_never().is_none(),
            "seeded manual refresh must not leave an unconsumed Notify permit"
        );
        manager.shutdown();
    }

    #[test]
    fn certificate_classification_preserves_problem_and_bounded_retries_skip_serious_errors() {
        let cert_outcome = |problem: CertificateProblem| {
            classify(ImapError::Net(NetError::Certificate(Box::new(
                crate::net::CertificateDetails {
                    problem,
                    subject: "CN=imap.example.com".into(),
                    issuer: "CN=Example CA".into(),
                    names: vec!["imap.example.com".into()],
                    not_before: String::new(),
                    not_after: String::new(),
                    self_signed: false,
                    sha256: "ab".repeat(32),
                },
            ))))
        };

        // 1. classify preserves `certificate_problem` and strips peer names from detail.
        let Outcome::Blocked(expired) = cert_outcome(CertificateProblem::Expired) else {
            panic!("expected Blocked");
        };
        assert_eq!(expired.code, SyncFailureCode::Certificate);
        assert_eq!(
            expired.certificate_problem,
            Some(CertificateProblem::Expired)
        );
        assert!(expired.detail.is_none());
        assert!(!expired.will_retry);

        // 2. Never-synced account stops immediately even on Expired.
        let mut retries = 0;
        let (outcome, delay) = resolve_certificate_rejection(
            cert_outcome(CertificateProblem::Expired),
            false,
            false,
            &mut retries,
        );
        assert_eq!(retries, 0);
        assert!(delay.is_none());
        assert!(matches!(
            outcome,
            Outcome::Blocked(SyncFailure {
                code: SyncFailureCode::Certificate,
                certificate_problem: Some(CertificateProblem::Expired),
                will_retry: false,
                ..
            })
        ));

        // 3. Single-shot manual retry stops immediately.
        let mut retries = 0;
        let (outcome, delay) = resolve_certificate_rejection(
            cert_outcome(CertificateProblem::Expired),
            true,
            true,
            &mut retries,
        );
        assert_eq!(retries, 0);
        assert!(delay.is_none());
        assert!(matches!(outcome, Outcome::Blocked(_)));

        // 4. Serious and unclassified certificate problems never auto-retry even when previously synced.
        for serious in [
            CertificateProblem::Revoked,
            CertificateProblem::BadSignature,
            CertificateProblem::WrongPurpose,
        ] {
            let mut retries = 0;
            let (outcome, delay) =
                resolve_certificate_rejection(cert_outcome(serious), true, false, &mut retries);
            assert_eq!(retries, 0);
            assert!(delay.is_none());
            assert!(matches!(
                outcome,
                Outcome::Blocked(SyncFailure {
                    code: SyncFailureCode::Certificate,
                    certificate_problem: Some(p),
                    will_retry: false,
                    ..
                }) if p == serious
            ));
        }
        let mut retries = 0;
        let (unclassified, delay) = resolve_certificate_rejection(
            Outcome::Blocked(failure(SyncFailureCode::Certificate, None, false)),
            true,
            false,
            &mut retries,
        );
        assert_eq!(retries, 0);
        assert!(delay.is_none());
        assert!(matches!(unclassified, Outcome::Blocked(_)));

        // 5. Previously-synced account retries non-serious certificate problems with
        //    CERT_RETRY_DELAYS, then escalates to Blocked.
        let mut retries = 0;
        for expected_delay in CERT_RETRY_DELAYS {
            let (outcome, delay) = resolve_certificate_rejection(
                cert_outcome(CertificateProblem::Expired),
                true,
                false,
                &mut retries,
            );
            assert_eq!(delay, Some(expected_delay));
            assert!(matches!(
                outcome,
                Outcome::Transient(SyncFailure {
                    code: SyncFailureCode::Certificate,
                    certificate_problem: Some(CertificateProblem::Expired),
                    will_retry: true,
                    ..
                })
            ));
        }
        assert_eq!(retries, MAX_CERT_REJECTION_RETRIES);
        let (escalated, delay) = resolve_certificate_rejection(
            cert_outcome(CertificateProblem::Expired),
            true,
            false,
            &mut retries,
        );
        assert!(delay.is_none());
        assert!(matches!(
            escalated,
            Outcome::Blocked(SyncFailure {
                code: SyncFailureCode::Certificate,
                certificate_problem: Some(CertificateProblem::Expired),
                will_retry: false,
                ..
            })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn stopped_certificate_recovers_on_refresh_verified_and_non_serious_online_event() {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": config(json!({"kind": "direct"}))
                }))
                .unwrap(),
            )
            .unwrap();
        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );

        async fn park_stopped_cert(
            manager: &SyncManager,
            account_id: &str,
            problem: CertificateProblem,
        ) -> u32 {
            manager.restart(account_id);
            let old_gen = manager.states().pop().unwrap().generation;
            let worker = manager.workers.lock().unwrap().remove(account_id);
            if let Some(worker) = worker {
                worker.abort();
                let _ = worker.await;
            }
            let watcher = manager.watchers.lock().unwrap().remove(account_id);
            if let Some(watcher) = watcher {
                let _ = manager.stop_watcher(watcher);
            }
            {
                let mut states = manager.shared.states.lock().unwrap();
                let state = states.get_mut(account_id).unwrap();
                state.phase = SyncPhase::Failed;
                let mut cert_failure = failure(SyncFailureCode::Certificate, None, false);
                cert_failure.certificate_problem = Some(problem);
                state.failure = Some(cert_failure);
            }
            old_gen
        }

        // 1. Agent refresh never restarts a stopped Certificate worker.
        let gen1 = park_stopped_cert(&manager, &account.id, CertificateProblem::Expired).await;
        assert!(!manager.refresh_for_agent(&account.id));
        assert_eq!(manager.states().pop().unwrap().generation, gen1);

        // 2. Manual user refresh restarts into a new single-shot generation.
        assert!(manager.refresh(&account.id));
        let after_refresh = manager.states().pop().unwrap();
        assert!(after_refresh.generation > gen1);
        assert_eq!(after_refresh.phase, SyncPhase::Syncing);
        assert!(after_refresh.failure.is_none());

        // 3. Connection verification success resumes a stopped Certificate worker.
        let gen2 = park_stopped_cert(&manager, &account.id, CertificateProblem::Expired).await;
        assert!(manager.recover_after_verified(&account.id));
        let after_verified = manager.states().pop().unwrap();
        assert!(after_verified.generation > gen2);
        assert_eq!(after_verified.phase, SyncPhase::Syncing);
        assert!(after_verified.failure.is_none());

        // 4. Network-online probes a stopped non-serious Certificate worker once,
        //    but leaves serious certificate errors stopped.
        let gen3 = park_stopped_cert(&manager, &account.id, CertificateProblem::Revoked).await;
        manager.notify_network_online();
        assert_eq!(
            manager.states().pop().unwrap().generation,
            gen3,
            "serious certificate problems must not auto-probe on network-online"
        );

        tokio::time::advance(Duration::from_secs(4)).await;
        let gen4 = park_stopped_cert(&manager, &account.id, CertificateProblem::Expired).await;
        manager.notify_network_online();
        let after_online = manager.states().pop().unwrap();
        assert!(
            after_online.generation > gen4,
            "non-serious certificate failure should probe once when network returns"
        );
        assert!(
            !manager.watchers.lock().unwrap().contains_key(&account.id),
            "network-online certificate recovery runs in single-shot mode without upfront watcher"
        );

        // 4b. Backfill wake probes a stopped non-serious Certificate worker once,
        //     but leaves serious certificate errors stopped.
        let gen4b_revoked =
            park_stopped_cert(&manager, &account.id, CertificateProblem::Revoked).await;
        manager.wake_backfill(&account.id);
        assert_eq!(
            manager.states().pop().unwrap().generation,
            gen4b_revoked,
            "serious certificate problems must not auto-probe on wake_backfill"
        );

        let gen4b_expired =
            park_stopped_cert(&manager, &account.id, CertificateProblem::Expired).await;
        manager.wake_backfill(&account.id);
        let after_wake_backfill = manager.states().pop().unwrap();
        assert!(
            after_wake_backfill.generation > gen4b_expired,
            "non-serious certificate failure should probe once on wake_backfill"
        );
        assert!(
            !manager.watchers.lock().unwrap().contains_key(&account.id),
            "wake_backfill certificate recovery runs in single-shot mode without upfront watcher"
        );

        // 5. Manual-sync accounts stopped on Certificate must not auto-probe on network-online
        //    or wake_backfill.
        {
            let mut svc = service.lock().unwrap();
            let current = svc.get(&account.id).unwrap();
            svc.update_profile(crate::accounts::types::UpdateProfileRequest {
                account_id: account.id.clone(),
                profile: crate::accounts::types::AccountProfileInput {
                    display_name: current.display_name,
                    color: current.color,
                    sender_name: current.sender_name,
                    use_provider_icon: current.use_provider_icon,
                    sync_window: current.sync_window,
                    sync_interval: Some(SyncInterval::Manual),
                    offline_window: current.offline_window,
                },
            })
            .unwrap();
        }
        manager.on_account_sync_interval_changed(&account.id);
        tokio::time::advance(Duration::from_secs(4)).await;
        let gen5 = park_stopped_cert(&manager, &account.id, CertificateProblem::Expired).await;
        manager.notify_network_online();
        assert_eq!(
            manager.states().pop().unwrap().generation,
            gen5,
            "manual-sync account must not auto-probe on network-online"
        );
        manager.wake_backfill(&account.id);
        assert_eq!(
            manager.states().pop().unwrap().generation,
            gen5,
            "manual-sync account must not auto-probe on wake_backfill"
        );

        // 6. Side connections (write-back) stay blocked during bounded Certificate retry.
        {
            let mut states = manager.shared.states.lock().unwrap();
            let state = states.get_mut(&account.id).unwrap();
            let mut retrying_cert = failure(SyncFailureCode::Certificate, None, true);
            retrying_cert.certificate_problem = Some(CertificateProblem::Expired);
            state.failure = Some(retrying_cert);
        }
        assert!(manager.shared.blocks_side_connections(&account.id));

        manager.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn cert_backoff_ignores_focus_and_routine_wakes_but_wakes_on_network_online_and_manual_refresh()
     {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": config(json!({"kind": "direct"}))
                }))
                .unwrap(),
            )
            .unwrap();
        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );

        // 1. Focus and routine wakes do not shorten CertBackoff, while network-online wakes immediately.
        let wake = Arc::new(SyncWake::default());
        let (activity_tx, mut activity_rx) = tokio::sync::watch::channel(Activity::Background);
        let mut health_rx = IdleHealth::watch_closed();
        let (_config_tx, mut config_rx) = tokio::sync::watch::channel(0u64);
        let shared = manager.shared.clone();
        let account_id = account.id.clone();
        let wake_task = wake.clone();
        let waiter = tokio::spawn(async move {
            let mut cadence = Cadence;
            wait_for_next_round(
                &Pause::CertBackoff(Duration::from_secs(60)),
                &mut cadence,
                &shared,
                &account_id,
                &wake_task,
                &mut activity_rx,
                &mut health_rx,
                &mut config_rx,
            )
            .await
        });
        tokio::task::yield_now().await;

        activity_tx.send(Activity::Active).unwrap();
        wake.notify();
        tokio::time::advance(Duration::from_secs(10)).await;
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());

        wake.notify_network_online();
        assert!(waiter.await.unwrap());

        // 2. Manual refresh also wakes CertBackoff immediately.
        let wake = Arc::new(SyncWake::default());
        let (_activity_tx2, mut activity_rx) = tokio::sync::watch::channel(Activity::Background);
        let mut health_rx = IdleHealth::watch_closed();
        let (_config_tx2, mut config_rx) = tokio::sync::watch::channel(0u64);
        let shared = manager.shared.clone();
        let account_id = account.id.clone();
        let wake_task = wake.clone();
        let waiter = tokio::spawn(async move {
            let mut cadence = Cadence;
            wait_for_next_round(
                &Pause::CertBackoff(Duration::from_secs(60)),
                &mut cadence,
                &shared,
                &account_id,
                &wake_task,
                &mut activity_rx,
                &mut health_rx,
                &mut config_rx,
            )
            .await
        });
        tokio::task::yield_now().await;
        wake.notify_manual_refresh();
        assert!(waiter.await.unwrap());

        manager.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn auth_backoff_waits_full_cooldown_across_focus_and_background_wakes_until_manual_refresh()
     {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": config(json!({"kind": "direct"}))
                }))
                .unwrap(),
            )
            .unwrap();
        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );
        let wake = Arc::new(SyncWake::default());
        let (activity_tx, mut activity_rx) = tokio::sync::watch::channel(Activity::Background);
        let mut health_rx = IdleHealth::watch_closed();
        let (_config_tx, mut config_rx) = tokio::sync::watch::channel(0u64);
        let shared = manager.shared.clone();
        let account_id = account.id.clone();
        let wake_task = wake.clone();
        let waiter = tokio::spawn(async move {
            let mut cadence = Cadence;
            wait_for_next_round(
                &Pause::AuthBackoff(Duration::from_secs(30)),
                &mut cadence,
                &shared,
                &account_id,
                &wake_task,
                &mut activity_rx,
                &mut health_rx,
                &mut config_rx,
            )
            .await
        });
        tokio::task::yield_now().await;

        // Window focus, ordinary wakes, and network-online must not cut auth cooldown short.
        activity_tx.send(Activity::Active).unwrap();
        wake.notify();
        wake.notify_network_online();
        tokio::time::advance(Duration::from_secs(10)).await;
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());

        // Explicit manual refresh cuts the cooldown immediately.
        wake.notify_manual_refresh();
        assert!(waiter.await.unwrap());
        manager.shutdown();
    }

    #[test]
    fn oauth_rejection_retries_up_to_cap_then_escalates_to_signin_required() {
        let mut rejections = 0;
        for round in 0..MAX_OAUTH_REJECTION_RETRIES {
            let resolved = resolve_oauth_rejection(Outcome::OAuthRejected, &mut rejections);
            assert!(
                matches!(
                    resolved,
                    Outcome::Transient(SyncFailure {
                        code: SyncFailureCode::Protocol,
                        will_retry: true,
                        ..
                    })
                ),
                "round {round}"
            );
        }
        assert_eq!(rejections, MAX_OAUTH_REJECTION_RETRIES);
        let escalated = resolve_oauth_rejection(Outcome::OAuthRejected, &mut rejections);
        assert!(matches!(
            escalated,
            Outcome::Blocked(SyncFailure {
                code: SyncFailureCode::SignInRequired,
                will_retry: false,
                ..
            })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn refresh_restarts_stopped_signin_required_only_when_oauth_grant_is_usable() {
        use crate::accounts::types::{AccountConfigInput, RouteInput};
        use crate::auth::{GrantBinding, TokenSet, VerifiedAuthorization};
        let directory = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let mut service = AccountService::open(directory.path(), secrets.clone()).unwrap();
        let registration = crate::providers::oauth::lookup("microsoft-personal")
            .unwrap()
            .registration()
            .clone();
        let connection = registration.mail_connection("lin@outlook.com");
        let request = crate::accounts::types::CreateAccountRequest {
            request_id: uuid::Uuid::new_v4().to_string(),
            config: AccountConfigInput {
                display_name: "Outlook".into(),
                color: None,
                sender_name: None,
                use_provider_icon: true,
                sync_window: None,
                sync_interval: None,
                offline_window: None,
                email_address: "lin@outlook.com".into(),
                provider_id: Some(registration.id.clone()),
                connection,
                authentication: crate::accounts::types::AuthenticationInput::OAuth2 {
                    configuration: crate::accounts::types::OAuth2Configuration {
                        provider_id: registration.id.clone(),
                        issuer: "https://login.microsoftonline.com/9188040d-6c67-4c5b-b112-36a304b66dad/v2.0".into(),
                        client_registration_id: registration.registration_id.clone(),
                        custom_client_id: None,
                        authorization_subject: Some("9188040d-6c67-4c5b-b112-36a304b66dad/00000000-0000-0000-0000-000000000001".into()),
                        target_mailbox_resource: Some("lin@outlook.com".into()),
                        reauthorization: crate::accounts::types::OAuthReauthorizationMode::Browser,
                        can_send: true,
                        can_write: true,
                    },
                },
                route: RouteInput::Direct,
            },
        };
        let authorization = VerifiedAuthorization {
            binding: GrantBinding {
                provider_id: registration.id.clone(),
                issuer:
                    "https://login.microsoftonline.com/9188040d-6c67-4c5b-b112-36a304b66dad/v2.0"
                        .into(),
                client_registration_id: registration.registration_id.clone(),
                client_id: registration.client_id.clone(),
                subject:
                    "9188040d-6c67-4c5b-b112-36a304b66dad/00000000-0000-0000-0000-000000000001"
                        .into(),
                mailbox: "lin@outlook.com".into(),
                grant_id: uuid::Uuid::new_v4().to_string(),
                generation: 1,
                resource: registration.resource.clone(),
                scopes: registration.scopes.clone(),
            },
            tokens: TokenSet {
                access_token: SecretValue::new("access".into()),
                refresh_token: Some(SecretValue::new("refresh".into())),
                expires_at: 3600,
                target: None,
                scopes: registration.scopes.clone(),
                client_secret: None,
            },
        };
        let account = service
            .create_oauth(request, authorization, registration.clone())
            .unwrap();
        assert!(service.oauth_grant_usable(&account.id));
        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );
        manager.restart(&account.id);
        let initial_gen = manager.states().pop().unwrap().generation;
        // Simulate worker exhausted retries and stopped with SignInRequired
        // while the stored refresh token is still intact.
        let worker = manager.workers.lock().unwrap().remove(&account.id).unwrap();
        worker.abort();
        let _ = worker.await;
        {
            let mut states = manager.shared.states.lock().unwrap();
            let state = states.get_mut(&account.id).unwrap();
            state.phase = SyncPhase::Failed;
            state.failure = Some(failure(SyncFailureCode::SignInRequired, None, false));
        }

        assert!(!manager.refresh_for_agent(&account.id));
        assert!(manager.refresh(&account.id));
        let restarted = manager.states().pop().unwrap();
        assert!(restarted.generation > initial_gen);
        assert!(restarted.failure.is_none());

        // When the grant itself has no refresh token (simulating a persisted
        // invalid_grant cleanup), refresh must NOT restart a stopped
        // SignInRequired worker.
        let revoked_auth = VerifiedAuthorization {
            binding: GrantBinding {
                provider_id: registration.id.clone(),
                issuer:
                    "https://login.microsoftonline.com/9188040d-6c67-4c5b-b112-36a304b66dad/v2.0"
                        .into(),
                client_registration_id: registration.registration_id.clone(),
                client_id: registration.client_id.clone(),
                subject:
                    "9188040d-6c67-4c5b-b112-36a304b66dad/00000000-0000-0000-0000-000000000001"
                        .into(),
                mailbox: "lin@outlook.com".into(),
                grant_id: uuid::Uuid::new_v4().to_string(),
                generation: 1,
                resource: registration.resource.clone(),
                scopes: registration.scopes.clone(),
            },
            tokens: TokenSet {
                access_token: SecretValue::new(String::new()),
                refresh_token: None,
                expires_at: 0,
                target: None,
                scopes: registration.scopes.clone(),
                client_secret: None,
            },
        };
        let revoked_account = {
            let mut service = crate::accounts::lock_service(&service);
            let updated = service
                .reauthorize_oauth(&account.id, account.revision, revoked_auth, registration)
                .unwrap();
            assert!(!service.oauth_grant_usable(&account.id));
            updated
        };
        let _ = revoked_account;
        let worker = manager.workers.lock().unwrap().remove(&account.id);
        if let Some(worker) = worker {
            worker.abort();
            let _ = worker.await;
        }
        let gen_before_revoked = manager.states().pop().unwrap().generation;
        {
            let mut states = manager.shared.states.lock().unwrap();
            let state = states.get_mut(&account.id).unwrap();
            state.phase = SyncPhase::Failed;
            state.failure = Some(failure(SyncFailureCode::SignInRequired, None, false));
        }
        assert!(!manager.refresh(&account.id));
        assert_eq!(
            manager.states().pop().unwrap().generation,
            gen_before_revoked
        );
        manager.shutdown();
    }

    #[test]
    fn backoff_grows_from_one_second_to_five_minutes() {
        let within = |failures, low: u64, high: f64| {
            let wait = backoff(failures).as_secs_f64();
            assert!(
                wait >= low as f64 && wait <= high,
                "attempt {failures}: {wait}s"
            );
        };
        within(0, 1, 1.25);
        within(1, 2, 2.5);
        within(5, 32, 40.0);
        within(9, 300, 375.0);
        within(u32::MAX, 300, 375.0);
    }

    #[test]
    fn proxy_failures_are_reported_as_proxy_problems() {
        let Outcome::Transient(failure) = classify(ImapError::Net(NetError::Proxy("407".into())))
        else {
            panic!("proxy failure should be transient");
        };
        assert_eq!(failure.code, SyncFailureCode::Proxy);
        assert!(failure.detail.unwrap().contains("407"));
    }

    #[tokio::test]
    async fn proxy_response_secrets_do_not_reach_sync_state_or_trigger_direct_fallback() {
        use crate::accounts::types::ProxyKind;
        use crate::net::{self, NetRoute, ProxyRoute};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        for (response, detail) in [
            (
                "HTTP/1.1 403 private-password-marker\r\nX-Private: private-header-marker\r\n\r\n",
                "proxy failed: proxy refused the tunnel (HTTP 403)",
            ),
            (
                "HTTP/1.1 407 private-password-marker\r\nX-Private: private-header-marker\r\n\r\n",
                "proxy failed: proxy authentication required or rejected",
            ),
            (
                "HTTP/1.1 200private-password-marker\r\nX-Private: private-header-marker\r\n\r\n",
                "proxy failed: invalid HTTP proxy response",
            ),
        ] {
            let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let target_port = target.local_addr().unwrap().port();
            let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy_port = proxy.local_addr().unwrap().port();
            let server = tokio::spawn(async move {
                let (mut socket, _) = proxy.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(socket.read_u8().await.unwrap());
                    assert!(request.len() < 4096);
                }
                socket.write_all(response.as_bytes()).await.unwrap();
            });
            let route = NetRoute {
                image_proxy_dns: false,
                proxy: Some(ProxyRoute {
                    kind: ProxyKind::HttpConnect,
                    host: "127.0.0.1".into(),
                    port: proxy_port,
                    auth: None,
                }),
                ..NetRoute::default()
            };
            let error = net::connect(&route, "127.0.0.1", target_port)
                .await
                .expect_err("proxy rejection must stop the connection");
            let Outcome::Transient(failure) = classify(error.into()) else {
                panic!("proxy rejection should remain retryable");
            };
            assert_eq!(failure.code, SyncFailureCode::Proxy);
            assert!(failure.will_retry);
            assert_eq!(failure.detail.as_deref(), Some(detail));
            let state_payload = serde_json::to_string(&failure).unwrap();
            assert!(!state_payload.contains("private-password-marker"));
            assert!(!state_payload.contains("private-header-marker"));
            server.await.unwrap();
            assert!(matches!(
                target.into_std().unwrap().accept(),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
            ));
        }
    }

    #[test]
    fn on_demand_folder_request_throttles_duplicates_until_manual_refresh() {
        let wake = SyncWake::default();
        assert!(wake.request_folder("folder-starred"));
        assert!(!wake.request_folder("folder-starred"));
        assert!(wake.request_folder("folder-important"));
        let taken = wake.take_requested_folders();
        assert_eq!(
            taken,
            HashSet::from(["folder-starred".to_owned(), "folder-important".to_owned()])
        );
        assert!(wake.take_requested_folders().is_empty());
        // Still within cooldown after draining.
        assert!(!wake.request_folder("folder-starred"));
        // Explicit full refresh clears the per-folder cooldown.
        wake.notify_reconcile_all();
        assert!(wake.request_folder("folder-starred"));
    }

    #[test]
    fn reconcile_targets_preserves_synced_on_demand_mirror_across_quiet_rounds() {
        let shared = Shared {
            service: Weak::new(),
            states: Mutex::new(HashMap::new()),
            global_sync_window: Mutex::new(SyncWindow::Days30),
            global_sync_interval: Mutex::new(SyncInterval::Minute1),
            focused_folders: Mutex::new(HashMap::new()),
            offline_notifier: Mutex::new(None),
            maintenance: None,
            readers: None,
            bodies: Weak::new(),
            writer_wakers: Mutex::new(HashMap::new()),
            pending_single_shot_auth: Mutex::new(HashMap::new()),
            sign_ins: Arc::default(),
            events: Arc::new(|_: &CoreEvent| {}),
        };
        let token = WorkerToken {
            account_id: "acc-1".into(),
            source: "src-1".into(),
            backend: crate::accounts::backend::MailBackend::ImapSmtp,
            revision: 1,
            generation: 1,
        };
        shared.states.lock().unwrap().insert(
            "acc-1".into(),
            AccountSyncState {
                account_id: "acc-1".into(),
                mailbox_source_id: Some("src-1".into()),
                generation: 1,
                sequence: 0,
                folder_revision: 0,
                folders: vec![
                    FolderSyncState {
                        folder_id: "inbox".into(),
                        phase: FolderSyncPhase::Idle,
                        last_synced_at: Some("2026-10-19T00:00:00Z".into()),
                        failure: None,
                        failure_since: None,
                        data_revision: 2,
                    },
                    FolderSyncState {
                        folder_id: "mirror-starred".into(),
                        phase: FolderSyncPhase::Waiting,
                        last_synced_at: Some("2026-10-19T00:00:00Z".into()),
                        failure: None,
                        failure_since: None,
                        data_revision: 1,
                    },
                ],
                phase: SyncPhase::Syncing,
                last_synced_at: None,
                failure: None,
                failure_since: None,
            },
        );

        let preserved = HashSet::from(["mirror-starred".to_owned()]);
        shared.reconcile_targets_with_preserved(
            &token,
            &[("inbox".into(), "INBOX".into())],
            &preserved,
            false,
        );
        let states = shared.states.lock().unwrap();
        let mirror = states["acc-1"]
            .folders
            .iter()
            .find(|f| f.folder_id == "mirror-starred")
            .expect("on-demand mirror folder state should be retained");
        assert_eq!(mirror.data_revision, 1);
        assert_eq!(mirror.phase, FolderSyncPhase::Idle);
        drop(states);

        // Once the folder disappears on the server (no longer in preserved), it is pruned.
        shared.reconcile_targets_with_preserved(
            &token,
            &[("inbox".into(), "INBOX".into())],
            &HashSet::new(),
            true,
        );
        let states = shared.states.lock().unwrap();
        assert!(
            !states["acc-1"]
                .folders
                .iter()
                .any(|f| f.folder_id == "mirror-starred")
        );
    }

    #[test]
    fn fast_round_begin_round_for_preserves_non_target_folder_phases_and_failures() {
        let shared = Shared {
            service: Weak::new(),
            states: Mutex::new(HashMap::new()),
            global_sync_window: Mutex::new(SyncWindow::Days30),
            global_sync_interval: Mutex::new(SyncInterval::Minute1),
            focused_folders: Mutex::new(HashMap::new()),
            offline_notifier: Mutex::new(None),
            maintenance: None,
            readers: None,
            bodies: Weak::new(),
            writer_wakers: Mutex::new(HashMap::new()),
            pending_single_shot_auth: Mutex::new(HashMap::new()),
            sign_ins: Arc::default(),
            events: Arc::new(|_: &CoreEvent| {}),
        };
        let token = WorkerToken {
            account_id: "acc-1".into(),
            source: "src-1".into(),
            backend: crate::accounts::backend::MailBackend::ImapSmtp,
            revision: 1,
            generation: 1,
        };
        shared.states.lock().unwrap().insert(
            "acc-1".into(),
            AccountSyncState {
                account_id: "acc-1".into(),
                mailbox_source_id: Some("src-1".into()),
                generation: 1,
                sequence: 0,
                folder_revision: 1,
                folders: vec![
                    FolderSyncState {
                        folder_id: "inbox".into(),
                        phase: FolderSyncPhase::Idle,
                        last_synced_at: Some("2026-10-19T00:00:00Z".into()),
                        failure: None,
                        failure_since: None,
                        data_revision: 3,
                    },
                    FolderSyncState {
                        folder_id: "archive".into(),
                        phase: FolderSyncPhase::Idle,
                        last_synced_at: Some("2026-10-19T00:00:00Z".into()),
                        failure: None,
                        failure_since: None,
                        data_revision: 2,
                    },
                    FolderSyncState {
                        folder_id: "broken".into(),
                        phase: FolderSyncPhase::Failed,
                        last_synced_at: None,
                        failure: Some(failure(SyncFailureCode::Protocol, Some("err".into()), true)),
                        failure_since: Some("2026-10-19T00:00:00Z".into()),
                        data_revision: 0,
                    },
                ],
                phase: SyncPhase::Failed,
                last_synced_at: None,
                failure: Some(failure(SyncFailureCode::Protocol, Some("err".into()), true)),
                failure_since: Some("2026-10-19T00:00:00Z".into()),
            },
        );

        let subset = HashSet::from(["inbox".to_owned()]);
        shared.begin_round_for(&token, Some(&subset));

        let states = shared.states.lock().unwrap();
        let state = &states["acc-1"];
        assert_eq!(state.phase, SyncPhase::Syncing);
        let phase_of = |id: &str| {
            state
                .folders
                .iter()
                .find(|f| f.folder_id == id)
                .unwrap()
                .phase
        };
        assert_eq!(phase_of("inbox"), FolderSyncPhase::Waiting);
        assert_eq!(phase_of("archive"), FolderSyncPhase::Idle);
        assert_eq!(phase_of("broken"), FolderSyncPhase::Failed);
    }

    #[tokio::test]
    async fn manual_interval_suppresses_idle_watcher_and_toggles_cleanly() {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": config(json!({"kind": "direct"}))
                }))
                .unwrap(),
            )
            .unwrap();
        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );

        // Configure global Manual BEFORE starting the account worker: no IDLE watcher spawned.
        manager.set_global_sync_interval(SyncInterval::Manual);
        manager.restart(&account.id);
        assert!(manager.workers.lock().unwrap().contains_key(&account.id));
        assert!(!manager.watchers.lock().unwrap().contains_key(&account.id));

        // Switching to Minute1 starts the IDLE watcher immediately.
        manager.set_global_sync_interval(SyncInterval::Minute1);
        assert!(manager.watchers.lock().unwrap().contains_key(&account.id));

        // Switching back to Manual stops the IDLE watcher.
        manager.set_global_sync_interval(SyncInterval::Manual);
        assert!(!manager.watchers.lock().unwrap().contains_key(&account.id));

        manager.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn focus_folder_and_network_online_wake_with_throttle() {
        use crate::mail::FolderRole;
        use crate::sync::folders::FolderRecord;

        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": config(json!({"kind": "direct"}))
                }))
                .unwrap(),
            )
            .unwrap();
        service
            .store_folders(
                &account.id,
                &account.mailbox_source_id,
                &[
                    FolderRecord {
                        remote_name: "INBOX".into(),
                        parent_remote_name: None,
                        name: "INBOX".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Inbox,
                        selectable: true,
                        attributes: vec![],
                        status: None,
                    },
                    FolderRecord {
                        remote_name: "Archive".into(),
                        parent_remote_name: None,
                        name: "Archive".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Archive,
                        selectable: true,
                        attributes: vec![],
                        status: None,
                    },
                ],
            )
            .unwrap();
        let archive_id = service
            .sync_folders(&account.id, &account.mailbox_source_id)
            .unwrap()
            .into_iter()
            .find(|(_, name)| name == "Archive")
            .unwrap()
            .0;

        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );
        manager.restart(&account.id);
        let worker = manager.workers.lock().unwrap().remove(&account.id).unwrap();
        worker.abort();
        let _ = worker.await;
        // Keep a placeholder running worker handle so `request_folder` and
        // `notify_network_online` observe a live account without opening sockets.
        manager
            .workers
            .lock()
            .unwrap()
            .insert(account.id.clone(), tokio::spawn(std::future::pending()));

        let wake = manager.wakers.lock().unwrap()[&account.id].clone();
        let _ = wake.notified().now_or_never();
        let _ = wake.take_requested_folders();

        // Focusing a selectable remote folder records it and requests a folder wake.
        manager.set_focused_folder(Some((account.id.clone(), archive_id.clone())));
        assert_eq!(
            manager.shared.focused_folder(&account.id).as_deref(),
            Some(archive_id.as_str())
        );
        assert!(wake.take_requested_folders().contains(&archive_id));
        let _ = wake.notified().now_or_never();

        // Clearing focus removes the focused folder entry.
        manager.set_focused_folder(None);
        assert_eq!(manager.shared.focused_folder(&account.id), None);

        // Network online wakes the worker, then throttles duplicates within 3s.
        manager.notify_network_online();
        assert!(wake.notified().now_or_never().is_some());
        manager.notify_network_online();
        assert!(wake.notified().now_or_never().is_none());
        tokio::time::advance(Duration::from_secs(4)).await;
        manager.notify_network_online();
        assert!(wake.notified().now_or_never().is_some());

        manager.shutdown();
    }

    #[tokio::test]
    async fn wake_after_sleep_skips_manual_accounts_and_reconcile_guards_hard_failed_workers() {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let manual_account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": config(json!({"kind": "direct"}))
                }))
                .unwrap(),
            )
            .unwrap();
        let mut timed_cfg = config(json!({"kind": "direct"}));
        timed_cfg["emailAddress"] = json!("timed@example.test");
        timed_cfg["imap"]["username"] = json!("timed@example.test");
        timed_cfg["smtp"]["username"] = json!("timed@example.test");
        let timed_account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": timed_cfg
                }))
                .unwrap(),
            )
            .unwrap();
        let mut manual_profile = service.get(&manual_account.id).unwrap();
        service
            .update_profile(crate::accounts::types::UpdateProfileRequest {
                account_id: manual_account.id.clone(),
                profile: crate::accounts::types::AccountProfileInput {
                    display_name: manual_profile.display_name.clone(),
                    color: manual_profile.color.take(),
                    sender_name: manual_profile.sender_name.take(),
                    use_provider_icon: manual_profile.use_provider_icon,
                    sync_window: manual_profile.sync_window,
                    sync_interval: Some(SyncInterval::Manual),
                    offline_window: manual_profile.offline_window,
                },
            })
            .unwrap();

        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );
        manager.restart(&manual_account.id);
        manager.restart(&timed_account.id);
        for id in [&manual_account.id, &timed_account.id] {
            let w = manager.workers.lock().unwrap().remove(id).unwrap();
            w.abort();
            let _ = w.await;
            manager
                .workers
                .lock()
                .unwrap()
                .insert(id.clone(), tokio::spawn(std::future::pending()));
        }
        let manual_wake = manager.wakers.lock().unwrap()[&manual_account.id].clone();
        let timed_wake = manager.wakers.lock().unwrap()[&timed_account.id].clone();
        let _ = manual_wake.notified().now_or_never();
        let _ = timed_wake.notified().now_or_never();

        // 1. Sleep wake notifies timed accounts, never Manual accounts.
        wake_after_sleep(&manager.shared, &manager.watchers, &manager.wakers);
        assert!(manual_wake.notified().now_or_never().is_none());
        assert!(timed_wake.notified().now_or_never().is_some());

        // 2. A Manual account that failed with `will_retry == false` must NOT
        // get a new IDLE watcher or wake when switched to a timed interval.
        {
            let mut states = manager.shared.states.lock().unwrap();
            let state = states.get_mut(&manual_account.id).unwrap();
            state.phase = SyncPhase::Failed;
            state.failure = Some(failure(SyncFailureCode::Authentication, None, false));
        }
        service
            .lock()
            .unwrap()
            .update_profile(crate::accounts::types::UpdateProfileRequest {
                account_id: manual_account.id.clone(),
                profile: crate::accounts::types::AccountProfileInput {
                    display_name: "Work".into(),
                    color: None,
                    sender_name: None,
                    use_provider_icon: true,
                    sync_window: None,
                    sync_interval: Some(SyncInterval::Minute1),
                    offline_window: None,
                },
            })
            .unwrap();
        manager.on_account_sync_interval_changed(&manual_account.id);
        assert!(
            !manager
                .watchers
                .lock()
                .unwrap()
                .contains_key(&manual_account.id)
        );
        assert!(manual_wake.notified().now_or_never().is_none());

        manager.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn ews_account_toggles_push_watcher_with_manual_interval() {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let ews_account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": {
                        "displayName": "Exchange",
                        "color": null,
                        "emailAddress": "alice@corp.example",
                        "providerId": "exchange",
                        "backend": "ews",
                        "ews": {
                            "url": "https://127.0.0.1:1/EWS/Exchange.asmx",
                            "username": "alice@corp.example"
                        },
                        "authentication": {
                            "kind": "password",
                            "mode": "shared",
                            "password": { "action": "replace", "value": "secret" }
                        },
                        "route": { "kind": "direct" }
                    }
                }))
                .unwrap(),
            )
            .unwrap();

        let service = Arc::new(Mutex::new(service));
        let manager = SyncManager::new(
            service.clone(),
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        );

        manager.set_global_sync_interval(SyncInterval::Manual);
        manager.restart(&ews_account.id);
        assert!(
            !manager
                .watchers
                .lock()
                .unwrap()
                .contains_key(&ews_account.id)
        );

        manager.set_global_sync_interval(SyncInterval::Minute1);
        assert!(
            manager
                .watchers
                .lock()
                .unwrap()
                .contains_key(&ews_account.id)
        );

        manager.set_global_sync_interval(SyncInterval::Manual);
        assert!(
            !manager
                .watchers
                .lock()
                .unwrap()
                .contains_key(&ews_account.id)
        );

        manager.shutdown();
    }
}
