//! On-demand body work is independent of periodic header synchronization.
//! All short database operations acquire service before flights. Cancellation
//! removes the flight under those same locks, including for queued blocking work.
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use tokio::{
    runtime::Handle,
    sync::{Semaphore, watch},
    task::AbortHandle,
};
use uuid::Uuid;

use crate::{
    AppError, ErrorCode,
    accounts::{AccountService, backend::MailBackend, sync_plan::PlanError},
    diagnostics::{
        BodyFetchMode, BodyFetchOutcome, BodyFetchStage, DiagnosticBackend, DiagnosticEvent,
        DiagnosticSink, ImapLoginChannel,
    },
    events::{BodyDownloadProgress, CoreEvent, Events},
    imap::{self, ImapError},
    mail::{
        BodyFailureCode, BodyState, EmailDetail, FolderRole,
        render::{self, MAX_MESSAGE_BYTES, SANITIZER_VERSION},
    },
    net::http::{HttpConnection, KeptConnection},
    settings::OfflineWindow,
    storage::bodies::{BlobStore, BodyIdentity, CachedBody, StoredBlob},
    sync::{
        diagnostics::{account_alias, message_alias},
        sign_in::SignInFor,
    },
};

mod offline;
mod registry;

type Outcome = Result<(), AppError>;
type Waiter = watch::Receiver<Option<FlightOutcome>>;
const PREFETCH_MAX_BYTES: usize = 1024 * 1024;
const PREFETCH_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PREFETCH_FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const PREFETCH_NOTIFY_BATCH: usize = 4;
const PREFETCH_SKIPPED_CAP: usize = 256;
const MAX_BODY_FETCH_ATTEMPTS: u32 = 3;
const LOCAL_REBUILD_CONCURRENCY: usize = 4;
#[cfg(not(test))]
const PREFETCH_PACE: Duration = Duration::from_millis(250);
#[cfg(test)]
const PREFETCH_PACE: Duration = Duration::ZERO;
const OFFLINE_CANDIDATE_BATCH: u32 = 64;
const OFFLINE_QUARANTINE_CAP: usize = 2048;
#[cfg(not(test))]
const OFFLINE_PACE: Duration = Duration::from_millis(150);
#[cfg(test)]
const OFFLINE_PACE: Duration = Duration::ZERO;
#[cfg(not(test))]
const OFFLINE_IDLE_RESCAN: Duration = Duration::from_secs(60);
#[cfg(test)]
const OFFLINE_IDLE_RESCAN: Duration = Duration::from_millis(40);
#[cfg(not(test))]
const OFFLINE_EMIT_INTERVAL: Duration = Duration::from_millis(200);
#[cfg(test)]
const OFFLINE_EMIT_INTERVAL: Duration = Duration::ZERO;

#[derive(Clone)]
enum FlightOutcome {
    Ready,
    /// A download failed and wrote `body_state = 'failed'` to SQLite.
    RecordedFailure(BodyFailureCode, u32),
    /// A forced reload failed while preserving an already-cached ready body.
    PreservedFailure(BodyFailureCode, u32),
    /// Speculative prefetch skipped this message for a message-specific reason
    /// (e.g. actual size above cap, stale UID, or malformed MIME).
    PrefetchSkipped,
    /// Speculative prefetch stopped the account pass for a transport/account error.
    PrefetchAborted,
    Err(AppError),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadMode {
    Foreground,
    Full,
    /// Interruptible full read without any offline window or pin demand.
    Backup,
    ForceReload,
    CachedOnly,
    Neighbor,
    /// A background offline download: always fetches the complete RFC 5322
    /// payload and is interruptible by foreground work. When `pin` is true
    /// (explicit `keep_offline` or one-shot), the committed body is pinned.
    Offline {
        pin: bool,
    },
}

// The refresh and ordinary slots can coexist. Only the owner of the
// outstanding SQLite transition may undo it when leaving the registry.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyClaim {
    Waiting,
    Downloading,
    Preserving,
    Rebuilding,
}

#[derive(Clone)]
struct Token {
    id: Uuid,
    identity: BodyIdentity,
    prefetch: bool,
    warm_only: bool,
    force_reload: bool,
    force_full: bool,
    claim: BodyClaim,
    repair: Option<StoredBlob>,
    content: Option<registry::DownloadKey>,
    offline: bool,
    backup: bool,
    /// Set to false when the offline cache is cleared while a flight shared
    /// with a foreground reader is still running: the reader gets its body
    /// but the commit must not pin it.
    offline_pin: Arc<AtomicBool>,
}

type OfflineWakeHook = Arc<dyn Fn(&str) + Send + Sync>;

struct Flight {
    token: Token,
    interruptible: bool,
    result: watch::Sender<Option<FlightOutcome>>,
    abort: AbortHandle,
}

impl Flight {
    fn release_claim(&self, service: &mut AccountService, current: &BodyIdentity) -> Outcome {
        let mut original = self.token.identity.clone();
        // A credentials restart changes the revision, not the stored original.
        original.account_revision = current.account_revision;
        if !original.same_message(current) {
            return Ok(());
        }
        match self.token.claim {
            BodyClaim::Downloading => {
                service.body_reset(current)?;
            }
            BodyClaim::Rebuilding => service.storage_mut().interrupt_body_rebuild(current)?,
            BodyClaim::Preserving | BodyClaim::Waiting => {}
        }
        Ok(())
    }
}

struct OfflineWorker {
    run_id: Uuid,
    wake: Arc<tokio::sync::Notify>,
    /// Set when a wake arrives; the worker checks it under the flights lock
    /// before exiting so a notification can never be lost.
    dirty: Arc<AtomicBool>,
    /// Set by an explicit user retry (or network recovery) so the worker
    /// resets backoff counters and per-message attempt budgets immediately.
    manual_retry: Arc<AtomicBool>,
    abort: AbortHandle,
    pause_reason: Option<crate::mail::OfflinePauseReason>,
}

/// How long a healthy IMAP body connection is kept and how it is looked after
/// while parked. Kept with the flights so tests can shorten it.
#[derive(Clone, Copy)]
struct SessionTiming {
    /// A parked connection closes this long after its last download or warm-up,
    /// so opening the next message soon after reading one skips the new
    /// connection, TLS handshake, login and EXAMINE. Graph connections follow
    /// it too; the rest is about IMAP only.
    idle_ttl: Duration,
    /// A parked connection sends NOOP this often. That keeps servers and NAT or
    /// proxy tables from dropping it and finds a dead one before it is needed.
    keepalive: Duration,
    /// Reusing a connection that has not answered for this long first sends
    /// NOOP, so one that died silently (sleep, network change) costs a short
    /// probe instead of a full body-fetch timeout.
    probe_after: Duration,
    /// Upper bound for one keep-alive or reuse NOOP.
    probe_timeout: Duration,
}

impl Default for SessionTiming {
    fn default() -> Self {
        Self {
            idle_ttl: Duration::from_secs(5 * 60),
            keepalive: Duration::from_secs(30),
            probe_after: Duration::from_secs(45),
            probe_timeout: Duration::from_secs(5),
        }
    }
}

#[derive(Default)]
struct Flights {
    messages: registry::Registry,
    backoff: HashMap<(String, String), (Instant, Duration)>,
    accounts: HashMap<String, Arc<Semaphore>>,
    idle_sessions: HashMap<String, IdleBodySession>,
    /// The same for accounts that read bodies over Microsoft Graph.
    idle_http: HashMap<String, IdleHttpConnection>,
    /// The one task per account that warms up a body connection or looks after
    /// the parked one. Only the registered task may park a connection, so
    /// removing its entry (restart, retire, shutdown) also stops a late park.
    session_tasks: HashMap<String, (Uuid, AbortHandle)>,
    timing: SessionTiming,
    offline_window: OfflineWindow,
    offline_window_revision: u64,
    account_offline_windows: HashMap<String, OfflineWindow>,
    prefetch_accounts: HashMap<String, (Uuid, AbortHandle)>,
    prefetch_skipped: HashMap<String, HashSet<String>>,
    offline_workers: HashMap<String, OfflineWorker>,
    offline_one_shot: HashMap<String, HashSet<String>>,
    /// Completed one-shot folders whose permanent failures stay visible until
    /// cleared or replaced. Display-only: never treated as queued work.
    offline_one_shot_failures: HashMap<String, HashSet<String>>,
    /// Per-account single-message offline quarantine (`message_id -> (folder_id, code)`)
    /// for repeated per-message protocol failures or partial-upgrade parse failures so
    /// one broken message never head-of-line blocks the rest of the account's queue.
    offline_quarantined: HashMap<String, HashMap<String, (String, BodyFailureCode)>>,
}

impl Flights {
    fn owns_session_task(&self, account_id: &str, task: Uuid) -> bool {
        self.session_tasks
            .get(account_id)
            .is_some_and(|(id, _)| *id == task)
    }

    fn release_session_task(&mut self, account_id: &str, task: Uuid) {
        if self.owns_session_task(account_id, task) {
            self.session_tasks.remove(account_id);
        }
    }

    fn stop_session_task(&mut self, account_id: &str) {
        if let Some((_, abort)) = self.session_tasks.remove(account_id) {
            abort.abort();
        }
    }

    /// Closes the account's parked connection and stops whatever task opens or
    /// looks after one.
    fn close_idle(&mut self, account_id: &str) {
        self.idle_sessions.remove(account_id);
        self.idle_http.remove(account_id);
        self.stop_session_task(account_id);
    }

    fn account_gate(&mut self, account_id: &str) -> Arc<Semaphore> {
        self.accounts
            .entry(account_id.to_owned())
            .or_insert_with(|| Arc::new(Semaphore::new(1)))
            .clone()
    }

    pub(super) fn effective_offline_window(&self, account_id: &str) -> OfflineWindow {
        self.account_offline_windows
            .get(account_id)
            .copied()
            .unwrap_or(self.offline_window)
    }

    pub(super) fn any_offline_window_enabled(&self) -> bool {
        self.offline_window.is_enabled()
            || self
                .account_offline_windows
                .values()
                .any(|window| window.is_enabled())
    }
}

struct IdleBodySession {
    mailbox_source_id: String,
    account_revision: u32,
    selected: Option<(String, u32)>,
    /// The last download or warm-up; the idle lifetime counts from here.
    last_used: Instant,
    /// The last time the server answered on this connection, NOOP included.
    last_alive: Instant,
    session: imap::Session,
}

impl IdleBodySession {
    fn matches_account(&self, identity: &BodyIdentity, ttl: Duration) -> bool {
        self.mailbox_source_id == identity.mailbox_source_id
            && self.account_revision == identity.account_revision
            && self.last_used.elapsed() < ttl
    }

    fn selected_matches(&self, identity: &BodyIdentity, ttl: Duration) -> bool {
        self.matches_account(identity, ttl)
            && self.selected.as_ref().is_some_and(|(folder, validity)| {
                folder == &identity.remote_name && *validity == identity.uid_validity
            })
            && self.session.is_body_reusable()
    }
}

/// A parked HTTPS connection to Microsoft Graph. It carries no sign-in of its
/// own: every request brings its token.
struct IdleHttpConnection {
    mailbox_source_id: String,
    account_revision: u32,
    /// The last download or warm-up; the idle lifetime counts from here.
    last_used: Instant,
    connection: HttpConnection,
}

impl IdleHttpConnection {
    fn new(identity: &BodyIdentity, connection: HttpConnection) -> Self {
        Self {
            mailbox_source_id: identity.mailbox_source_id.clone(),
            account_revision: identity.account_revision,
            last_used: Instant::now(),
            connection,
        }
    }
}

struct Shared {
    managed_storage: bool,
    managed_wake: Option<Arc<tokio::sync::Notify>>,
    window_slot: tokio::sync::Mutex<offline::WindowSlot>,
    service: Weak<Mutex<AccountService>>,
    readers: Option<Weak<crate::accounts::ReadServicePool>>,
    flights: Mutex<Flights>,
    rebuild_gate: Arc<Semaphore>,
    diagnostics: Option<DiagnosticSink>,
    events: Option<Events>,
    /// Installed lazily from `notify_offline` so foreground commits can wake
    /// an idle offline queue without holding a weak reference at construction.
    offline_wake: Mutex<Option<OfflineWakeHook>>,
    /// Newly cached/pinned message IDs per account waiting for the next
    /// `CoreEvent::OfflineDownload` emit.
    offline_cached_ids: Mutex<HashMap<String, Vec<String>>>,
    #[cfg(test)]
    before_reuse: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    connector: Mutex<Option<TestConnector>>,
    #[cfg(test)]
    ews_fetcher: Mutex<Option<TestEwsFetcher>>,
}

struct ProgressReporter {
    events: Option<Events>,
    email_id: String,
    last_emit: Option<Instant>,
    last_downloaded: u64,
    last_percent: u8,
    emitted_any: bool,
}

impl ProgressReporter {
    fn new(shared: &Shared, token: &Token) -> Self {
        Self {
            events: (!token.prefetch && !token.offline && !token.backup)
                .then(|| shared.events.clone())
                .flatten(),
            email_id: token.identity.message_id.clone(),
            last_emit: None,
            last_downloaded: 0,
            last_percent: 0,
            emitted_any: false,
        }
    }

    fn reset_attempt(&mut self) {
        self.last_emit = None;
        self.last_downloaded = 0;
        self.last_percent = 0;
    }

    fn report(&mut self, downloaded_bytes: u64, total_bytes: Option<u64>) {
        let Some(events) = &self.events else {
            return;
        };
        if downloaded_bytes == 0 {
            return;
        }
        if downloaded_bytes < self.last_downloaded {
            self.last_emit = None;
            self.last_percent = 0;
        }
        self.last_downloaded = downloaded_bytes;
        let percent = total_bytes
            .filter(|total| *total > 0)
            .map(|total| ((downloaded_bytes.saturating_mul(100)) / total).min(99) as u8);
        let now = Instant::now();
        let should_emit = match self.last_emit {
            None => {
                #[cfg(test)]
                {
                    total_bytes.is_none_or(|total| total >= 16 * 1024)
                }
                #[cfg(not(test))]
                {
                    total_bytes.is_none_or(|total| total >= 32 * 1024)
                }
            }
            Some(previous) => {
                #[cfg(test)]
                {
                    let _ = previous;
                    percent.is_some_and(|p| p >= self.last_percent.saturating_add(5))
                }
                #[cfg(not(test))]
                {
                    let elapsed = now.duration_since(previous);
                    elapsed >= Duration::from_millis(80)
                        || (percent.is_some_and(|p| p > self.last_percent)
                            && elapsed >= Duration::from_millis(40))
                }
            }
        };
        if !should_emit {
            return;
        }
        self.last_emit = Some(now);
        if let Some(p) = percent {
            self.last_percent = p;
        }
        self.emitted_any = true;
        events.emit(&CoreEvent::BodyDownloadProgress(BodyDownloadProgress {
            email_id: self.email_id.clone(),
            downloaded_bytes,
            total_bytes,
            done: false,
        }));
    }

    fn finish(&mut self, final_bytes: u64, force_emit: bool) {
        let Some(events) = &self.events else {
            return;
        };
        if !force_emit && !self.emitted_any {
            return;
        }
        self.emitted_any = false;
        events.emit(&CoreEvent::BodyDownloadProgress(BodyDownloadProgress {
            email_id: self.email_id.clone(),
            downloaded_bytes: final_bytes,
            total_bytes: Some(final_bytes),
            done: true,
        }));
    }
}

impl imap::BodyProgress for ProgressReporter {
    fn on_progress(&mut self, downloaded_bytes: u64, total_bytes: Option<u64>) {
        self.report(downloaded_bytes, total_bytes);
    }
}

impl Drop for ProgressReporter {
    fn drop(&mut self) {
        if self.emitted_any
            && let Some(events) = &self.events
        {
            events.emit(&CoreEvent::BodyDownloadProgress(BodyDownloadProgress {
                email_id: self.email_id.clone(),
                downloaded_bytes: 0,
                total_bytes: None,
                done: true,
            }));
        }
    }
}

#[derive(Clone, Copy)]
struct BodyMetrics {
    account: u64,
    message: u64,
    backend: DiagnosticBackend,
    mode: BodyFetchMode,
    started: Instant,
    queue_wait: Duration,
    connect: Duration,
    transfer: Duration,
    process: Duration,
    bytes_received: u64,
    session_reused: bool,
    attempts: u32,
}

impl BodyMetrics {
    fn new(
        account_id: &str,
        message_id: &str,
        backend: DiagnosticBackend,
        mode: BodyFetchMode,
        started: Instant,
    ) -> Self {
        Self {
            account: account_alias(account_id),
            message: message_alias(message_id),
            backend,
            mode,
            started,
            queue_wait: Duration::ZERO,
            connect: Duration::ZERO,
            transfer: Duration::ZERO,
            process: Duration::ZERO,
            bytes_received: 0,
            session_reused: false,
            attempts: 0,
        }
    }

    fn emit(
        &self,
        shared: &Shared,
        outcome: BodyFetchOutcome,
        stage: Option<BodyFetchStage>,
        failure: Option<BodyFailureCode>,
    ) {
        let Some(sink) = &shared.diagnostics else {
            return;
        };
        sink(DiagnosticEvent::BodyFetch {
            account: self.account,
            message: self.message,
            backend: self.backend,
            mode: self.mode,
            outcome,
            stage,
            elapsed_ms: elapsed_ms(self.started.elapsed()),
            queue_wait_ms: elapsed_ms(self.queue_wait),
            connect_ms: elapsed_ms(self.connect),
            transfer_ms: elapsed_ms(self.transfer),
            process_ms: elapsed_ms(self.process),
            bytes_received: self.bytes_received,
            session_reused: self.session_reused,
            attempts: self.attempts,
            failure,
        });
    }
}

fn elapsed_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn diagnostic_backend(service: &AccountService, account_id: &str) -> DiagnosticBackend {
    match service.account_backend(account_id) {
        Ok(MailBackend::Ews) => DiagnosticBackend::Exchange,
        Ok(MailBackend::Pop3) => DiagnosticBackend::Pop3,
        Ok(MailBackend::Graph) => DiagnosticBackend::Graph,
        _ => DiagnosticBackend::Imap,
    }
}

#[cfg(test)]
type TestConnector = tokio::sync::mpsc::UnboundedSender<
    tokio::sync::oneshot::Sender<Result<imap::Session, ImapError>>,
>;

#[cfg(test)]
type TestEwsFetcher = tokio::sync::mpsc::UnboundedSender<(
    usize,
    tokio::sync::oneshot::Sender<Result<Option<Vec<u8>>, ImapError>>,
)>;

/// Outcome of fetching a complete RFC 5322 body for export or backup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FullBodyFetchOutcome {
    Ready,
    PermanentFailure(BodyFailureCode),
    TransientFailure(BodyFailureCode, u32),
}

/// Why a blocking body download produced no detail. Server text never
/// travels with it; a failed download itself is recorded on the message.
#[derive(Debug)]
pub(crate) enum BlockingFetchError {
    /// No usable runtime to run the download on (closed, or the caller
    /// would block the only worker thread).
    Unavailable,
    Timeout,
    App(AppError),
}

pub(crate) struct BodyManager {
    shared: Arc<Shared>,
    runtime: Handle,
}

fn internal() -> AppError {
    AppError::new(ErrorCode::Internal)
}
fn stale() -> AppError {
    AppError::new(ErrorCode::NotFound)
}

fn wake_offline_hook(shared: &Shared, account_id: &str) {
    let hook = shared
        .offline_wake
        .lock()
        .ok()
        .and_then(|hook| hook.clone());
    if let Some(hook) = hook {
        hook(account_id);
    }
}

pub(super) enum ReadSource {
    Pool(Arc<crate::accounts::ReadServicePool>),
    Primary(Arc<Mutex<AccountService>>),
}

impl BodyManager {
    #[cfg(test)]
    pub(crate) fn set_test_connector(&self, connector: TestConnector) {
        *self.shared.connector.lock().unwrap() = Some(connector);
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn set_test_ews_fetcher(&self, fetcher: TestEwsFetcher) {
        *self.shared.ews_fetcher.lock().unwrap() = Some(fetcher);
    }

    #[cfg(test)]
    pub(crate) fn rebuild_gate(&self) -> Arc<Semaphore> {
        self.shared.rebuild_gate.clone()
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn clear_sessions_for_bench(&self) {
        if let Ok(mut flights) = self.shared.flights.lock() {
            flights.idle_sessions.clear();
            flights.idle_http.clear();
            for (_, (_, abort)) in flights.session_tasks.drain() {
                abort.abort();
            }
        }
    }

    pub(crate) fn new(
        service: &Arc<Mutex<AccountService>>,
        runtime: Handle,
        diagnostics: Option<DiagnosticSink>,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                managed_storage: false,
                managed_wake: None,
                window_slot: Default::default(),
                service: Arc::downgrade(service),
                readers: None,
                flights: Mutex::new(Flights::default()),
                rebuild_gate: Arc::new(Semaphore::new(LOCAL_REBUILD_CONCURRENCY)),
                diagnostics,
                events: None,
                offline_wake: Mutex::new(None),
                offline_cached_ids: Mutex::new(HashMap::new()),
                #[cfg(test)]
                before_reuse: Mutex::new(None),
                #[cfg(test)]
                connector: Mutex::new(None),
                #[cfg(test)]
                ews_fetcher: Mutex::new(None),
            }),
            runtime,
        }
    }

    pub(crate) fn with_managed_storage(
        mut self,
        managed: bool,
        wake: Arc<tokio::sync::Notify>,
    ) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.managed_storage = managed;
            shared.managed_wake = managed.then_some(wake);
        }
        self
    }

    pub(crate) fn with_readers(mut self, readers: &Arc<crate::accounts::ReadServicePool>) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.readers = Some(Arc::downgrade(readers));
        }
        self
    }

    /// Upgrades the read handle synchronously so callers spawning detached
    /// tasks hold a live reference before `runtime.spawn(...)` for
    /// `Closing::drop` drain tracking.
    pub(super) fn upgrade_read_source(&self) -> Option<ReadSource> {
        if let Some(weak) = &self.shared.readers {
            return weak.upgrade().map(ReadSource::Pool);
        }
        self.shared.service.upgrade().map(ReadSource::Primary)
    }

    pub(super) async fn spawn_read_with<T, F>(
        &self,
        source: ReadSource,
        f: F,
    ) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(&AccountService) -> Result<T, AppError> + Send + 'static,
    {
        self.runtime
            .spawn_blocking(move || match source {
                ReadSource::Pool(pool) => {
                    let service = pool.checkout()?;
                    f(&service)
                }
                ReadSource::Primary(service) => {
                    let service = crate::accounts::lock_service(&service);
                    f(&service)
                }
            })
            .await
            .map_err(|_| internal())?
    }

    /// Runs a pure read-only query on a pooled WAL snapshot connection when
    /// available, avoiding contention with the primary writer mutex. Upgrades
    /// the handle before spawning so shutdown drains wait for it.
    pub(super) async fn spawn_read<T, F>(&self, f: F) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(&AccountService) -> Result<T, AppError> + Send + 'static,
    {
        let source = self.upgrade_read_source().ok_or_else(internal)?;
        self.spawn_read_with(source, f).await
    }

    pub(crate) fn with_events(mut self, events: Events) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.events = Some(events);
        }
        self
    }

    /// A committed move can detach a position while its reader still owns
    /// the account semaphore. Release only tasks whose durable identity expired.
    pub(crate) fn retire_moved(&self, account: &str) {
        let Ok(flights) = self.shared.flights.lock() else {
            return;
        };
        if !flights
            .messages
            .values()
            .any(|f| f.token.identity.account_id == account)
        {
            return;
        }
        drop(flights);
        let shared = self.shared.clone();
        let account = account.to_owned();
        self.runtime.spawn_blocking(move || {
            let Some(service) = shared.service.upgrade() else {
                return;
            };
            let service = crate::accounts::lock_service(&service);
            let Ok(mut flights) = shared.flights.lock() else {
                return;
            };
            let stale_tasks = flights
                .messages
                .values()
                .filter(|f| {
                    f.token.identity.account_id == account
                        && matches!(service.body_current(&f.token.identity), Ok(false))
                })
                .map(|f| f.token.id)
                .collect::<Vec<_>>();
            for task in stale_tasks {
                if let Some(flight) = flights.messages.finish(task) {
                    flight.abort.abort();
                    flight
                        .result
                        .send_replace(Some(FlightOutcome::Err(stale())));
                }
            }
        });
    }

    pub(crate) async fn fetch(&self, id: String) -> Result<EmailDetail, AppError> {
        self.fetch_with_mode(id, ReadMode::Foreground).await
    }

    /// Aborts a live `ReadMode::Full` flight for `message_id` when no other
    /// waiter is subscribed, releasing the account semaphore immediately on
    /// transfer cancellation while leaving shared or offline flights intact.
    pub(crate) async fn abort_unshared_flight(&self, message_id: String) {
        let Some(service) = self.shared.service.upgrade() else {
            return;
        };
        let shared = self.shared.clone();
        let _ = self
            .runtime
            .spawn_blocking(move || {
                let mut service = crate::accounts::lock_service(&service);
                let Ok(mut flights) = shared.flights.lock() else {
                    return;
                };
                let can_abort = flights.messages.get(&message_id).is_some_and(|flight| {
                    flight.token.force_full
                        && flight.token.claim != BodyClaim::Rebuilding
                        && (!flight.token.offline || shared.managed_storage)
                        && !flight.token.force_reload
                        && flight.result.receiver_count() == 0
                });
                if can_abort && let Some(flight) = flights.messages.remove(&message_id) {
                    flight.abort.abort();
                    flight
                        .result
                        .send_replace(Some(FlightOutcome::Err(AppError::new(ErrorCode::Conflict))));
                    let _ = flight.release_claim(&mut service, &flight.token.identity);
                }
            })
            .await;
    }

    pub(crate) async fn fetch_full(&self, id: String) -> Result<EmailDetail, AppError> {
        self.fetch_with_mode(id, ReadMode::Full).await
    }

    /// Fetches the complete RFC 5322 body for folder export or backup,
    /// reusing active flights (including 4A's offline queue) and preserving
    /// readable partial caches on failure. Distinguishes permanent per-message
    /// skips from transient/account-level errors.
    pub(crate) async fn fetch_full_outcome(
        &self,
        id: String,
    ) -> Result<FullBodyFetchOutcome, AppError> {
        self.full_outcome(id, ReadMode::Full).await
    }

    pub(crate) async fn backup_original(
        &self,
        id: String,
    ) -> Result<FullBodyFetchOutcome, AppError> {
        self.full_outcome(id, ReadMode::Backup).await
    }

    async fn full_outcome(
        &self,
        id: String,
        mode: ReadMode,
    ) -> Result<FullBodyFetchOutcome, AppError> {
        let started = Instant::now();
        loop {
            let registered = match self.register(id.clone(), mode, started).await {
                Ok(Some(pair)) => pair,
                Ok(None) => {
                    return Ok(FullBodyFetchOutcome::PermanentFailure(
                        BodyFailureCode::Stale,
                    ));
                }
                Err(error)
                    if matches!(
                        error.code,
                        ErrorCode::BodyNotCached | ErrorCode::BodyFetchFailed
                    ) =>
                {
                    let service = self.shared.service.upgrade().ok_or_else(internal)?;
                    let msg_id = id.clone();
                    let code = self
                        .runtime
                        .spawn_blocking(move || {
                            let service = crate::accounts::lock_service(&service);
                            service
                                .prepare_email_read(&msg_id)
                                .ok()
                                .and_then(|read| read.finish().body_failure)
                                .unwrap_or(BodyFailureCode::Stale)
                        })
                        .await
                        .map_err(|_| internal())?;
                    return Ok(FullBodyFetchOutcome::PermanentFailure(
                        if code.is_retryable() {
                            BodyFailureCode::Stale
                        } else {
                            code
                        },
                    ));
                }
                Err(error) => return Err(error),
            };
            let (waiter, joined) = registered;
            match wait_for_body(waiter).await {
                FlightOutcome::Ready if joined => continue,
                FlightOutcome::Ready => break,
                FlightOutcome::RecordedFailure(code, revision)
                | FlightOutcome::PreservedFailure(code, revision) => {
                    return Ok(if code.is_retryable() {
                        FullBodyFetchOutcome::TransientFailure(code, revision)
                    } else {
                        FullBodyFetchOutcome::PermanentFailure(code)
                    });
                }
                FlightOutcome::PrefetchSkipped | FlightOutcome::PrefetchAborted if joined => {
                    continue;
                }
                FlightOutcome::Err(error) => return Err(error),
                _ => return Err(internal()),
            }
        }
        let (ready_full, revision) = self
            .spawn_read(move |service| {
                let identity = service.body_identity(&id)?;
                Ok((
                    service
                        .body_cache(&identity)?
                        .is_some_and(|cached| !cached.is_partial),
                    identity.account_revision,
                ))
            })
            .await?;
        if ready_full {
            Ok(FullBodyFetchOutcome::Ready)
        } else {
            Ok(FullBodyFetchOutcome::TransientFailure(
                BodyFailureCode::Protocol,
                revision,
            ))
        }
    }

    async fn fetch_with_mode(&self, id: String, mode: ReadMode) -> Result<EmailDetail, AppError> {
        let started = Instant::now();
        loop {
            let (waiter, joined) = self
                .register(id.clone(), mode, started)
                .await?
                .ok_or_else(stale)?;
            match wait_for_body(waiter).await {
                FlightOutcome::Ready if joined && mode == ReadMode::Full => continue,
                FlightOutcome::Ready => break,
                FlightOutcome::PreservedFailure(BodyFailureCode::TooLarge, _)
                    if joined && mode == ReadMode::Foreground =>
                {
                    continue;
                }
                FlightOutcome::RecordedFailure(..) | FlightOutcome::PreservedFailure(..)
                    if mode == ReadMode::Full =>
                {
                    return Err(AppError::new(ErrorCode::BodyFetchFailed));
                }
                FlightOutcome::RecordedFailure(..) | FlightOutcome::PreservedFailure(..) => break,
                FlightOutcome::PrefetchSkipped | FlightOutcome::PrefetchAborted if joined => {
                    continue;
                }
                FlightOutcome::Err(error) => return Err(error),
                _ => return Err(internal()),
            }
        }
        if self.shared.managed_storage {
            let message = id.clone();
            if let Some(read) = self
                .spawn_read(move |s| s.prepare_email_read_snapshot(&message))
                .await?
            {
                let detail = read.finish();
                if mode == ReadMode::Full && detail.summary.body_state != BodyState::Ready {
                    return Err(AppError::new(ErrorCode::BodyFetchFailed));
                }
                return Ok(detail);
            }
        }
        // Upgrade before handing off, so a closing core counts this reference.
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        self.runtime
            .spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                if mode == ReadMode::Full {
                    let identity = service.body_identity(&id)?;
                    let ready_full = service
                        .body_cache(&identity)?
                        .is_some_and(|cached| !cached.is_partial);
                    if !ready_full {
                        return Err(AppError::new(ErrorCode::BodyFetchFailed));
                    }
                }
                let read = service.prepare_email_read(&id)?;
                let detail = read.finish();
                if mode == ReadMode::Full
                    && detail.summary.body_state != crate::mail::BodyState::Ready
                {
                    return Err(AppError::new(ErrorCode::BodyFetchFailed));
                }
                Ok(detail)
            })
            .await
            .map_err(|_| internal())?
    }

    /// Re-fetches a remote-linked message body from the server even when a
    /// local cached body is already `ready`. Existing ready caches remain
    /// untouched in SQLite on failure, and the transient failure code is
    /// returned on the resulting DTO only.
    pub(crate) async fn refetch(&self, id: String) -> Result<EmailDetail, AppError> {
        let started = Instant::now();
        if let Ok(mut flights) = self.shared.flights.lock() {
            for quarantined in flights.offline_quarantined.values_mut() {
                quarantined.remove(&id);
            }
            flights.offline_quarantined.retain(|_, map| !map.is_empty());
        }
        let (waiter, _) = self
            .register(id.clone(), ReadMode::ForceReload, started)
            .await?
            .ok_or_else(stale)?;
        let preserved_failure = match wait_for_body(waiter).await {
            FlightOutcome::Ready | FlightOutcome::RecordedFailure(..) => None,
            FlightOutcome::PreservedFailure(code, _) => Some(code),
            FlightOutcome::Err(error) => return Err(error),
            FlightOutcome::PrefetchSkipped | FlightOutcome::PrefetchAborted => {
                return Err(internal());
            }
        };
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let mut detail = self
            .runtime
            .spawn_blocking(move || {
                let read = crate::accounts::lock_service(&service).prepare_email_read(&id)?;
                Ok::<_, AppError>(read.finish())
            })
            .await
            .map_err(|_| internal())??;
        if let Some(code) = preserved_failure {
            detail.body_failure = Some(code);
        }
        Ok(detail)
    }

    /// Download from a thread that may block (`spawn_blocking`, a host
    /// thread). The work runs on this manager's own runtime and the caller
    /// waits on a std channel, so it never depends on the caller's runtime.
    /// A caller on a current-thread runtime is refused instead of risking a
    /// deadlock; the wait is bounded by `timeout`.
    pub(crate) fn fetch_blocking(
        self: &Arc<Self>,
        id: String,
        timeout: std::time::Duration,
    ) -> Result<EmailDetail, BlockingFetchError> {
        if Handle::try_current().is_ok_and(|handle| {
            handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread
        }) {
            return Err(BlockingFetchError::Unavailable);
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let manager = self.clone();
        self.runtime.spawn(async move {
            let result = tokio::time::timeout(timeout, manager.fetch(id)).await;
            let _ = sender.send(result);
        });
        // The sender is dropped unsent if the runtime is shutting down.
        match receiver.recv() {
            Ok(Ok(result)) => result.map_err(BlockingFetchError::App),
            Ok(Err(_)) => Err(BlockingFetchError::Timeout),
            Err(_) => Err(BlockingFetchError::Unavailable),
        }
    }

    pub(crate) fn fetch_full_blocking(
        self: &Arc<Self>,
        id: String,
        timeout: std::time::Duration,
    ) -> Result<EmailDetail, BlockingFetchError> {
        if Handle::try_current().is_ok_and(|handle| {
            handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread
        }) {
            return Err(BlockingFetchError::Unavailable);
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let manager = self.clone();
        self.runtime.spawn(async move {
            let result = tokio::time::timeout(timeout, manager.fetch_full(id)).await;
            let _ = sender.send(result);
        });
        match receiver.recv() {
            Ok(Ok(result)) => result.map_err(BlockingFetchError::App),
            Ok(Err(_)) => Err(BlockingFetchError::Timeout),
            Err(_) => Err(BlockingFetchError::Unavailable),
        }
    }

    /// Blocking variant of [`Self::refresh`] for synchronous tool-layer reads
    /// that encounter an outdated `SANITIZER_VERSION` on an already-cached body.
    /// Never starts a network download (`ReadMode::CachedOnly`).
    pub(crate) fn refresh_blocking(
        self: &Arc<Self>,
        id: String,
        timeout: std::time::Duration,
    ) -> Result<(), BlockingFetchError> {
        if Handle::try_current().is_ok_and(|handle| {
            handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread
        }) {
            return Err(BlockingFetchError::Unavailable);
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let manager = self.clone();
        self.runtime.spawn(async move {
            let result = tokio::time::timeout(timeout, manager.refresh(id)).await;
            let _ = sender.send(result);
        });
        match receiver.recv() {
            Ok(Ok(result)) => result.map_err(BlockingFetchError::App),
            Ok(Err(_)) => Err(BlockingFetchError::Timeout),
            Err(_) => Err(BlockingFetchError::Unavailable),
        }
    }

    /// Resolves a deferred attachment stub of a cached partial body into what
    /// an on-demand section fetch needs. `None` when the body is not a partial
    /// plan, the part is not a deferred stub, or the account cannot read a
    /// section on demand; the caller then keeps its usual full-body path.
    async fn prepare_deferred_attachment(
        &self,
        email_id: String,
        part_index: usize,
    ) -> Result<Option<DeferredAttachmentRead>, AppError> {
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        self.runtime
            .spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                let identity = service.body_identity(&email_id)?;
                if service.account_backend(&identity.account_id)? != MailBackend::ImapSmtp {
                    return Ok::<_, AppError>(None);
                }
                if !service.body_is_partial(&identity)?
                    || !service.body_can_refetch_remote(&identity)?
                {
                    return Ok(None);
                }
                let Some((blob, _)) = service.body_attachment(&identity, part_index)? else {
                    return Ok(None);
                };
                let blobs = service.body_blobs();
                let raw = blobs.read(&blob).map_err(|_| internal())?;
                let Some(deferred) = render::deferred_attachment(&raw, part_index) else {
                    return Ok(None);
                };
                let plan = match service.sync_plan(&identity.account_id) {
                    Ok(plan) => plan,
                    Err(error) => return Err(plan_error(error)),
                };
                Ok(Some(DeferredAttachmentRead {
                    identity,
                    deferred,
                    plan,
                }))
            })
            .await
            .map_err(|_| internal())?
    }

    /// Fetches one deferred attachment of a cached partial body by reading
    /// only that MIME section from the IMAP server. Returns `Ok(None)` when the
    /// cached body is not a partial plan, the part is not a deferred stub, or
    /// the account cannot read a section on demand; the caller then keeps its
    /// usual full-body path.
    pub(crate) async fn fetch_deferred_attachment(
        &self,
        email_id: String,
        part_index: usize,
    ) -> Result<Option<Vec<u8>>, AppError> {
        let Some(read) = self
            .prepare_deferred_attachment(email_id, part_index)
            .await?
        else {
            return Ok(None);
        };
        let mut attempt = 1u32;
        loop {
            let error = match connect(&self.shared, &read.plan, SignInFor::User).await {
                Ok(mut session) => match read_deferred_section(&mut session, &read).await {
                    Ok(section) => {
                        return render::decode_deferred_attachment(&read.deferred, &section)
                            .map(Some)
                            .map_err(|_| AppError::new(ErrorCode::BodyFetchFailed));
                    }
                    Err(error) => error,
                },
                Err(error) => error,
            };
            if attempt >= MAX_BODY_FETCH_ATTEMPTS || !retryable_imap(&error, &read.plan) {
                return Err(body_failure_error(imap_failure(error)));
            }
            retry_pause(attempt, Uuid::new_v4()).await;
            attempt += 1;
        }
    }

    /// Streams one deferred attachment of a cached partial body to `sink`,
    /// decoding it while the IMAP section arrives instead of buffering the
    /// payload. Returns `Ok(false)` when the part cannot stream (not a
    /// deferred stub, a text part that needs the MIME parser's charset
    /// conversion, or a transfer encoding that is only decoded buffered).
    pub(crate) async fn stream_deferred_attachment(
        &self,
        email_id: String,
        part_index: usize,
        sink: &mut dyn crate::app::AttachmentSink,
    ) -> Result<bool, AppError> {
        let Some(read) = self
            .prepare_deferred_attachment(email_id, part_index)
            .await?
        else {
            return Ok(false);
        };
        if render::DeferredSectionDecoder::for_deferred(&read.deferred).is_none() {
            return Ok(false);
        }
        let mut attempt = 1u32;
        loop {
            let mut emitted_to_sink = false;
            let error = match connect(&self.shared, &read.plan, SignInFor::User).await {
                Ok(mut session) => {
                    let decoder = render::DeferredSectionDecoder::for_deferred(&read.deferred)
                        .expect("streamable deferred attachment checked above");
                    let mut decoding = DecodingAttachmentSink {
                        decoder,
                        sink,
                        decoded: Vec::new(),
                        emitted: false,
                    };
                    let outcome =
                        read_deferred_section_streaming(&mut session, &read, &mut decoding).await;
                    emitted_to_sink = decoding.emitted;
                    match outcome {
                        Ok(()) => {
                            decoding.decoder.finish_into(&mut decoding.decoded);
                            if !decoding.decoded.is_empty() {
                                decoding.sink.on_chunk(&decoding.decoded).await?;
                            }
                            return Ok(true);
                        }
                        Err(imap::SectionStreamError::Sink(error)) => return Err(error),
                        Err(imap::SectionStreamError::Imap(error)) => error,
                    }
                }
                Err(error) => error,
            };
            // Never retry after any decoded bytes have reached an un-rewindable sink:
            // restarting from byte 0 would concatenate a duplicate copy and corrupt the output.
            if emitted_to_sink
                || attempt >= MAX_BODY_FETCH_ATTEMPTS
                || !retryable_imap(&error, &read.plan)
            {
                return Err(body_failure_error(imap_failure(error)));
            }
            retry_pause(attempt, Uuid::new_v4()).await;
            attempt += 1;
        }
    }

    /// Blocking variant of [`Self::fetch_deferred_attachment`] for callers on
    /// a thread that may block.
    pub(crate) fn fetch_deferred_attachment_blocking(
        self: &Arc<Self>,
        email_id: String,
        part_index: usize,
        timeout: std::time::Duration,
    ) -> Result<Option<Vec<u8>>, BlockingFetchError> {
        if Handle::try_current().is_ok_and(|handle| {
            handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread
        }) {
            return Err(BlockingFetchError::Unavailable);
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let manager = self.clone();
        self.runtime.spawn(async move {
            let result = tokio::time::timeout(
                timeout,
                manager.fetch_deferred_attachment(email_id, part_index),
            )
            .await;
            let _ = sender.send(result);
        });
        match receiver.recv() {
            Ok(Ok(result)) => result.map_err(BlockingFetchError::App),
            Ok(Err(_)) => Err(BlockingFetchError::Timeout),
            Err(_) => Err(BlockingFetchError::Unavailable),
        }
    }

    /// Returns `true` while a local cached-body rebuild (`sanitizer_version`
    /// upgrade) is already in flight for `email_id`.
    pub(crate) fn has_cached_rebuild_in_flight(&self, email_id: &str) -> bool {
        self.shared
            .flights
            .lock()
            .ok()
            .and_then(|flights| {
                flights
                    .messages
                    .get(email_id)
                    .map(|flight| flight.token.claim == BodyClaim::Rebuilding)
            })
            .unwrap_or(false)
    }

    /// Protocol reads can rebuild an older sanitizer result but never start a
    /// missing message's network download merely because a URL was requested.
    pub(crate) async fn refresh(&self, id: String) -> Outcome {
        let started = Instant::now();
        let (waiter, _) = self
            .register(id, ReadMode::CachedOnly, started)
            .await?
            .ok_or_else(stale)?;
        match wait_for_body(waiter).await {
            FlightOutcome::Ready
            | FlightOutcome::RecordedFailure(..)
            | FlightOutcome::PreservedFailure(..) => Ok(()),
            FlightOutcome::Err(error) => Err(error),
            FlightOutcome::PrefetchSkipped | FlightOutcome::PrefetchAborted => Err(stale()),
        }
    }

    async fn register(
        &self,
        id: String,
        mode: ReadMode,
        started: Instant,
    ) -> Result<Option<(Waiter, bool)>, AppError> {
        let shared = self.shared.clone();
        let runtime = self.runtime.clone();
        self.runtime
            .spawn_blocking(move || register(shared, runtime, &id, mode, started))
            .await
            .map_err(|_| internal())?
    }

    /// Seeds initial global and per-account offline window overrides on startup
    /// before any host-driven settings push arrives.
    pub(crate) fn seed_offline_windows(
        &self,
        global: OfflineWindow,
        overrides: impl IntoIterator<Item = (String, OfflineWindow)>,
    ) {
        if let Ok(mut flights) = self.shared.flights.lock() {
            if flights.offline_window_revision == 0 {
                flights.offline_window = global;
            }
            flights.account_offline_windows.clear();
            for (account_id, window) in overrides {
                flights.account_offline_windows.insert(account_id, window);
            }
        }
    }

    pub(crate) fn set_offline_window(
        self: &Arc<Self>,
        window: OfflineWindow,
        revision: u64,
    ) -> Result<bool, AppError> {
        let mut wake_accounts: Vec<String> = Vec::new();
        let mut emit_accounts: Vec<String> = Vec::new();
        let changed = {
            let service = self.shared.service.upgrade().ok_or_else(internal)?;
            let mut service = crate::accounts::lock_service(&service);
            let mut flights = self.shared.flights.lock().map_err(|_| internal())?;
            if revision < flights.offline_window_revision {
                return Ok(false);
            }
            flights.offline_window_revision = revision;
            let changed = flights.offline_window != window;
            flights.offline_window = window;

            let accounts = service.list()?;
            flights.account_offline_windows.clear();
            for account in &accounts {
                if let Some(override_window) = account.offline_window {
                    flights
                        .account_offline_windows
                        .insert(account.id.clone(), override_window);
                }
            }

            if !window.is_enabled() {
                // Cancel only accounts inheriting the global window. Accounts
                // with an explicit per-account override keep running untouched.
                for account in &accounts {
                    if account.offline_window.is_none() {
                        if cancel_account_window_flights(&mut service, &mut flights, &account.id)? {
                            emit_accounts.push(account.id.clone());
                        }
                    } else if account
                        .offline_window
                        .is_some_and(OfflineWindow::is_enabled)
                        && !flights.offline_workers.contains_key(&account.id)
                    {
                        wake_accounts.push(account.id.clone());
                    }
                }
            } else {
                for account in &accounts {
                    let effective = flights.effective_offline_window(&account.id);
                    if !effective.is_enabled() {
                        continue;
                    }
                    if account.offline_window.is_none() {
                        if changed || !flights.offline_workers.contains_key(&account.id) {
                            wake_accounts.push(account.id.clone());
                            if changed {
                                emit_accounts.push(account.id.clone());
                            }
                        }
                    } else if !flights.offline_workers.contains_key(&account.id) {
                        wake_accounts.push(account.id.clone());
                    }
                }
            }
            changed
        };
        for account_id in emit_accounts {
            self.emit_offline_status_async(account_id);
        }
        for account_id in wake_accounts {
            self.notify_offline(&account_id);
        }
        Ok(changed)
    }

    pub(crate) fn set_account_offline_window(
        self: &Arc<Self>,
        account_id: &str,
        override_window: Option<OfflineWindow>,
    ) -> Result<(), AppError> {
        let mut wake = false;
        let mut emit = false;
        {
            let service = self.shared.service.upgrade().ok_or_else(internal)?;
            let mut service = crate::accounts::lock_service(&service);
            // A newer override may already have committed before this wake.
            let override_window = if self.shared.managed_storage {
                service.storage().load(account_id)?.account.offline_window
            } else {
                override_window
            };
            let mut flights = self.shared.flights.lock().map_err(|_| internal())?;
            let previous_effective = flights.effective_offline_window(account_id);
            match override_window {
                Some(window) => {
                    flights
                        .account_offline_windows
                        .insert(account_id.to_owned(), window);
                }
                None => {
                    flights.account_offline_windows.remove(account_id);
                }
            }
            let next_effective = flights.effective_offline_window(account_id);
            if !next_effective.is_enabled() {
                if cancel_account_window_flights(&mut service, &mut flights, account_id)?
                    || previous_effective.is_enabled()
                {
                    emit = true;
                }
            } else if next_effective != previous_effective {
                wake = true;
                emit = true;
            }
        }
        if emit {
            self.emit_offline_status_async(account_id.to_owned());
        }
        if wake {
            self.notify_offline(account_id);
        }
        Ok(())
    }

    pub(crate) fn prefetch_neighbors(
        self: &Arc<Self>,
        id: String,
        on_cached: impl FnMut(Vec<String>) + Send + 'static,
    ) {
        if !self.shared.flights.lock().is_ok_and(|flights| {
            flights.any_offline_window_enabled() && !flights.idle_sessions.is_empty()
        }) {
            return;
        }
        let manager = self.clone();
        self.runtime.spawn_blocking(move || {
            let Some(service) = manager.shared.service.upgrade() else {
                return;
            };
            let Ok(identity) = crate::accounts::lock_service(&service).body_identity(&id) else {
                return;
            };
            if manager.shared.flights.lock().is_ok_and(|flights| {
                flights
                    .effective_offline_window(&identity.account_id)
                    .is_enabled()
                    && flights
                        .idle_sessions
                        .get(&identity.account_id)
                        .is_some_and(|idle| {
                            idle.selected_matches(&identity, flights.timing.idle_ttl)
                        })
            }) {
                manager.start_prefetch(identity.account_id, id, on_cached);
            }
        });
    }

    fn start_prefetch(
        self: &Arc<Self>,
        account_id: String,
        anchor_id: String,
        mut on_cached: impl FnMut(Vec<String>) + Send + 'static,
    ) {
        let Ok(mut flights) = self.shared.flights.lock() else {
            return;
        };
        if !flights.effective_offline_window(&account_id).is_enabled()
            || flights.prefetch_accounts.contains_key(&account_id)
        {
            return;
        }
        let run_id = Uuid::new_v4();
        let manager = self.clone();
        let account = account_id.clone();
        let job = self.runtime.spawn(async move {
            struct Guard {
                shared: Arc<Shared>,
                account_id: String,
                run_id: Uuid,
            }
            impl Drop for Guard {
                fn drop(&mut self) {
                    if let Ok(mut flights) = self.shared.flights.lock()
                        && flights
                            .prefetch_accounts
                            .get(&self.account_id)
                            .is_some_and(|(id, _)| *id == self.run_id)
                    {
                        flights.prefetch_accounts.remove(&self.account_id);
                    }
                }
            }
            let _guard = Guard {
                shared: manager.shared.clone(),
                account_id: account.clone(),
                run_id,
            };
            manager
                .prefetch_recent(&account, anchor_id, &mut on_cached)
                .await;
        });
        flights
            .prefetch_accounts
            .insert(account_id, (run_id, job.abort_handle()));
    }

    fn is_prefetch_skipped(&self, account_id: &str, message_id: &str) -> bool {
        self.shared
            .flights
            .lock()
            .ok()
            .and_then(|flights| {
                flights
                    .prefetch_skipped
                    .get(account_id)
                    .map(|set| set.contains(message_id))
            })
            .unwrap_or(false)
    }

    async fn prefetch_recent(
        &self,
        account_id: &str,
        anchor_id: String,
        on_cached: &mut (impl FnMut(Vec<String>) + Send),
    ) {
        let Some(service) = self.shared.service.upgrade() else {
            return;
        };
        let mode = ReadMode::Neighbor;
        let candidates = self
            .runtime
            .spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                service.body_prefetch_neighbors(&anchor_id)
            })
            .await;
        let Ok(Ok(candidates)) = candidates else {
            return;
        };
        let mut pending_notify = Vec::new();
        let mut attempted_any = false;
        for id in candidates {
            if self.is_prefetch_skipped(account_id, &id) {
                continue;
            }
            if attempted_any && !PREFETCH_PACE.is_zero() {
                tokio::time::sleep(PREFETCH_PACE).await;
            }
            match self.register(id.clone(), mode, Instant::now()).await {
                Ok(Some((waiter, _))) => {
                    attempted_any = true;
                    match wait_for_body(waiter).await {
                        FlightOutcome::Ready => {
                            pending_notify.push(id);
                            if pending_notify.len() >= PREFETCH_NOTIFY_BATCH {
                                on_cached(std::mem::take(&mut pending_notify));
                            }
                        }
                        FlightOutcome::PrefetchSkipped => continue,
                        FlightOutcome::PrefetchAborted
                        | FlightOutcome::RecordedFailure(..)
                        | FlightOutcome::PreservedFailure(..)
                        | FlightOutcome::Err(_) => break,
                    }
                }
                Ok(None) => continue,
                Err(_) => break,
            }
        }
        if !pending_notify.is_empty() {
            on_cached(pending_notify);
        }
    }

    /// Caller holds service after a successful account update. No new flight or
    /// blocking commit can race the reset, and failed account updates do not
    /// cancel a previously valid download.
    pub(crate) fn restart(
        &self,
        account_id: &str,
        service: &mut AccountService,
    ) -> Result<(), AppError> {
        let mut flights = self.shared.flights.lock().map_err(|_| internal())?;
        if let Some((_, abort)) = flights.prefetch_accounts.remove(account_id) {
            abort.abort();
        }
        if let Some(worker) = flights.offline_workers.remove(account_id) {
            worker.abort.abort();
        }
        flights.offline_one_shot.remove(account_id);
        flights.offline_one_shot_failures.remove(account_id);
        flights.offline_quarantined.remove(account_id);
        flights.close_idle(account_id);
        flights.prefetch_skipped.remove(account_id);
        let mut failure = None;
        for flight in flights.messages.take_account(account_id) {
            let id = flight.token.identity.message_id.clone();
            flight.abort.abort();
            // The current identity may have a new revision. Reset only the
            // exact message registered by the removed old flight; a new flight
            // cannot begin while service and flights are held.
            match service.body_identity(&id) {
                Ok(identity) => {
                    if let Err(error) = flight.release_claim(service, &identity) {
                        failure = Some(error);
                    }
                }
                Err(error) if error.code == ErrorCode::NotFound => {}
                Err(error) => failure = Some(error),
            }
            flight
                .result
                .send_replace(Some(FlightOutcome::Err(AppError::new(ErrorCode::Conflict))));
        }
        failure.map_or(Ok(()), Err)
    }

    /// Caller holds the service lock after deletion. No new flight can be
    /// registered, and already queued completions observe the missing account.
    pub(crate) fn retire(&self, account_id: &str) {
        let mut flights = self
            .shared
            .flights
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some((_, abort)) = flights.prefetch_accounts.remove(account_id) {
            abort.abort();
        }
        if let Some(worker) = flights.offline_workers.remove(account_id) {
            worker.abort.abort();
        }
        flights.offline_one_shot.remove(account_id);
        flights.offline_one_shot_failures.remove(account_id);
        flights.offline_quarantined.remove(account_id);
        flights.account_offline_windows.remove(account_id);
        flights.close_idle(account_id);
        flights.prefetch_skipped.remove(account_id);
        for flight in flights.messages.take_account(account_id) {
            flight.abort.abort();
            flight
                .result
                .send_replace(Some(FlightOutcome::Err(stale())));
        }
    }
}

impl BodyManager {
    /// Stops every body download; the core is closing. Returns the stopped
    /// tasks so the caller can wait for them to finish.
    pub(crate) fn shutdown(&self) -> Vec<AbortHandle> {
        let mut stopped = Vec::new();
        if let Ok(mut flights) = self.shared.flights.lock() {
            flights.offline_window = OfflineWindow::Off;
            flights.account_offline_windows.clear();
            flights.idle_sessions.clear();
            flights.idle_http.clear();
            flights.prefetch_skipped.clear();
            for (_, (_, abort)) in flights.prefetch_accounts.drain() {
                abort.abort();
                stopped.push(abort);
            }
            for (_, (_, abort)) in flights.session_tasks.drain() {
                abort.abort();
                stopped.push(abort);
            }
            for (_, worker) in flights.offline_workers.drain() {
                worker.abort.abort();
                stopped.push(worker.abort);
            }
            flights.offline_one_shot.clear();
            flights.offline_one_shot_failures.clear();
            flights.offline_quarantined.clear();
            for (_, flight) in flights.messages.drain() {
                flight.abort.abort();
                flight
                    .result
                    .send_replace(Some(FlightOutcome::Err(internal())));
                stopped.push(flight.abort);
            }
        }
        stopped
    }
}

impl Drop for BodyManager {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn register(
    shared: Arc<Shared>,
    runtime: Handle,
    id: &str,
    mode: ReadMode,
    started: Instant,
) -> Result<Option<(Waiter, bool)>, AppError> {
    let service_arc = shared.service.upgrade().ok_or_else(internal)?;
    let mut service = crate::accounts::lock_service(&service_arc);
    let identity = service.body_identity(id)?;
    if shared.managed_storage
        && !matches!(mode, ReadMode::ForceReload | ReadMode::Backup)
        && let Some(copy) = service.storage().linked_copy(id)?
    {
        let files = service.body_blobs();
        drop(service);
        let good = files.verify_for_use(&copy.blob);
        service = crate::accounts::lock_service(&service_arc);
        if !service.body_current(&identity)?
            || service.storage().linked_copy(id)?.as_ref() != Some(&copy)
        {
            return Err(stale());
        }
        match good {
            Ok(true) => {
                if mode == ReadMode::Neighbor {
                    return Ok(None);
                }
                let (_, rx) = watch::channel(Some(FlightOutcome::Ready));
                return Ok(Some((rx, false)));
            }
            result => copy.withdraw(
                &service.storage().db,
                if result.is_err() {
                    "unavailable"
                } else {
                    "corrupt"
                },
            )?,
        }
    }
    // A valid rendering alone can serve the reader. Operations promising
    // the entire message must prove the bytes, even for a ready cache.
    let mut repair = None;
    if matches!(
        mode,
        ReadMode::Full | ReadMode::Backup | ReadMode::Offline { .. }
    ) && let Some(raw) = service.storage().body_raw(&identity)?
        && !service.body_is_partial(&identity)?
    {
        let blobs = service.body_blobs();
        drop(service);
        let good = blobs.verify_for_use(&raw)?;
        service = crate::accounts::lock_service(&service_arc);
        if service.storage().body_raw(&identity)?.as_ref() != Some(&raw) {
            return Err(stale());
        }
        if !good {
            if !service.body_can_refetch_remote(&identity)? {
                let (_, rx) = watch::channel(Some(FlightOutcome::PreservedFailure(
                    BodyFailureCode::Corrupt,
                    identity.account_revision,
                )));
                return Ok(Some((rx, false)));
            }
            repair = Some(raw);
        }
    }
    let backend = diagnostic_backend(&service, &identity.account_id);
    if (mode == ReadMode::Backup || shared.managed_storage)
        && repair.is_none()
        && service.storage().body_raw(&identity)?.is_none()
    {
        repair = crate::storage::backup::repair_reference(&service.storage().db, &identity)?;
    }
    let diagnostic_mode = match mode {
        ReadMode::Foreground | ReadMode::Full | ReadMode::ForceReload => BodyFetchMode::Foreground,
        ReadMode::CachedOnly => BodyFetchMode::Refresh,
        ReadMode::Neighbor => BodyFetchMode::Prefetch,
        ReadMode::Backup | ReadMode::Offline { .. } => BodyFetchMode::Offline,
    };
    let mut flights = shared.flights.lock().map_err(|_| internal())?;
    let prefetch = mode == ReadMode::Neighbor;
    let offline_pin = match mode {
        ReadMode::Offline { pin } => Some(pin),
        _ => None,
    };
    let backup = mode == ReadMode::Backup;
    let offline = offline_pin.is_some() || backup;
    if let Some(pin) = offline_pin {
        // Serialize the queue eligibility check with preference changes and
        // cache clearing under the same service -> flights lock order: a
        // cleared, paused, or window-disabled folder must not start a new flight.
        let one_shot = flights
            .offline_one_shot
            .get(&identity.account_id)
            .is_some_and(|ids| ids.contains(&identity.folder_id));
        let window_on = flights
            .effective_offline_window(&identity.account_id)
            .is_enabled();
        let queued = service
            .offline_folder_spec(&identity.folder_id)?
            .is_some_and(|spec| {
                spec.account_id == identity.account_id
                    && !spec.sync_paused
                    && if pin {
                        spec.keep_offline || one_shot
                    } else {
                        window_on && spec.eligible_for_window
                    }
            });
        if shared.managed_storage {
            let Some(cutoff) = flights
                .effective_offline_window(&identity.account_id)
                .cutoff_rfc3339(chrono::Utc::now())
            else {
                return Ok(None);
            };
            if pin || !service.storage().db.prepare_cached("SELECT EXISTS(SELECT 1 FROM messages WHERE id=?1 AND (?2 IS NULL OR received_at>=?2))")?.query_row(rusqlite::params![id,cutoff],|r|r.get::<_,bool>(0))? {return Ok(None)}
        }
        if !queued {
            return Ok(None);
        }
    }
    let warm_only = mode == ReadMode::Neighbor;
    let force_reload = mode == ReadMode::ForceReload;
    // Above the whole-message bound a complete MIME download can never
    // succeed. An explicit reload then keeps the reading strategy
    // (BODYSTRUCTURE partial plan) instead of forcing an impossible transfer.
    let oversize = identity
        .size
        .is_some_and(|size| size > MAX_MESSAGE_BYTES as u64);
    let force_full = match mode {
        ReadMode::Full | ReadMode::Backup | ReadMode::Offline { .. } => true,
        ReadMode::ForceReload => !oversize,
        _ if repair.is_some() => true,
        _ => false,
    };
    if prefetch {
        if !flights
            .effective_offline_window(&identity.account_id)
            .is_enabled()
            || flights.messages.values().any(|flight| {
                flight.token.claim != BodyClaim::Rebuilding
                    && flight.token.identity.account_id == identity.account_id
            })
        {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let ttl = flights.timing.idle_ttl;
        if warm_only
            && !flights
                .idle_sessions
                .get(&identity.account_id)
                .is_some_and(|idle| idle.selected_matches(&identity, ttl))
        {
            return Ok(None);
        }
        if flights
            .prefetch_skipped
            .get(&identity.account_id)
            .is_some_and(|skipped| skipped.contains(id))
            || identity
                .size
                .is_none_or(|size| size > PREFETCH_MAX_BYTES as u64)
            || !service
                .get(&identity.account_id)?
                .connection
                .backend()
                .capabilities()
                .supports_on_demand_body
        {
            return Ok(None);
        }
    } else if mode != ReadMode::CachedOnly
        && let Some(skipped) = flights.prefetch_skipped.get_mut(&identity.account_id)
    {
        skipped.remove(id);
    }
    if offline
        && let Some(flight) = flights.messages.get(id)
        && flight.token.prefetch
        && flight.interruptible
        && flight.token.identity.same_message(&identity)
    {
        // A durable offline download supersedes a speculative prefetch flight
        // for the same message.
        if let Some(flight) = flights.messages.remove(id) {
            flight.abort.abort();
            flight
                .result
                .send_replace(Some(FlightOutcome::Err(AppError::new(ErrorCode::Conflict))));
            flight.release_claim(&mut service, &flight.token.identity)?;
        }
    }
    if matches!(mode, ReadMode::Foreground | ReadMode::CachedOnly)
        && flights
            .messages
            .get(id)
            .is_some_and(|flight| flight.token.identity.same_message(&identity))
        && let Some(cached) = service.body_cache(&identity)?
        && cached.sanitizer_version == SANITIZER_VERSION
    {
        // Reading priority: an offline full-MIME upgrade in progress must not
        // make opening a message with a readable partial cache wait for it.
        let (tx, rx) = watch::channel(Some(FlightOutcome::Ready));
        drop(tx);
        if mode == ReadMode::Foreground {
            let metrics = BodyMetrics::new(
                &identity.account_id,
                &identity.message_id,
                backend,
                diagnostic_mode,
                started,
            );
            drop(flights);
            drop(service);
            metrics.emit(&shared, BodyFetchOutcome::CacheHit, None, None);
        }
        return Ok(Some((rx, false)));
    }
    let prefer_partial = repair.is_none()
        && mode == ReadMode::Foreground
        && matches!(backend, DiagnosticBackend::Imap)
        && imap::prefer_partial(identity.size, identity.has_attachment);
    if prefer_partial
        && flights
            .messages
            .get(id)
            .is_some_and(|f| f.interruptible && f.token.force_full)
    {
        interrupt_prefetch(&mut service, &mut flights, id)?;
    }
    if let Some(flight) = flights.messages.lookup(id, force_reload)
        && flight.token.identity.same_message(&identity)
    {
        if mode == ReadMode::CachedOnly {
            if flight.token.claim == BodyClaim::Preserving {
                let (tx, rx) = watch::channel(Some(FlightOutcome::Ready));
                drop(tx);
                return Ok(Some((rx, false)));
            }
            if flight.token.claim != BodyClaim::Rebuilding {
                return Err(stale());
            }
            flight.interruptible = false;
            return Ok(Some((flight.result.subscribe(), flight.token.prefetch)));
        }
        {
            if offline_pin == Some(true) {
                flight.token.offline_pin.store(true, Ordering::SeqCst);
            }
            if !offline || (backup && flight.token.offline) {
                flight.interruptible = false;
            }
            return Ok(Some((
                flight.result.subscribe(),
                flight.token.prefetch
                    || (matches!(
                        mode,
                        ReadMode::Full | ReadMode::Backup | ReadMode::Offline { .. }
                    ) && !flight.token.force_full)
                    || (mode == ReadMode::Foreground && flight.token.force_full),
            )));
        }
    }
    if let Some(flight) = flights.messages.remove_slot(id, force_reload) {
        flight.abort.abort();
        flight
            .result
            .send_replace(Some(FlightOutcome::Err(stale())));
        flight.release_claim(&mut service, &identity)?;
    }
    let cached = service.body_cache(&identity)?;
    if mode == ReadMode::CachedOnly && cached.is_none() {
        return Err(stale());
    }
    if prefetch && cached.is_some() {
        return Ok(None);
    }
    // A forced reload waits for the current ordinary task. It never consumes
    // that task's result as its own successful refresh.
    let prior = if force_reload {
        flights.messages.get(id).map(|f| f.result.subscribe())
    } else {
        None
    };
    if !force_reload
        && cached.is_none()
        && mode != ReadMode::CachedOnly
        && let Some(flight) = flights.messages.lookup(id, true)
        && flight.token.identity.same_message(&identity)
    {
        return Ok(Some((flight.result.subscribe(), true)));
    }
    let content = if !force_reload
        && !prefer_partial
        && !prefetch
        && repair.is_none()
        && mode != ReadMode::CachedOnly
        && (cached.is_none() || (force_full && cached.as_ref().is_some_and(|c| c.is_partial)))
    {
        service
            .storage()
            .original_plan(&identity)?
            .key
            .map(|key| registry::DownloadKey(key, identity.account_revision))
    } else {
        None
    };
    let dependency = content
        .as_ref()
        .and_then(|key| flights.messages.dependency(key, !offline));
    let (run_cached, preserve_ready_cache) = if force_reload {
        if !service.body_can_refetch_remote(&identity)? {
            let on_demand = service
                .get(&identity.account_id)?
                .connection
                .backend()
                .capabilities()
                .supports_on_demand_body;
            let outcome = if cached.is_some() && on_demand {
                FlightOutcome::PreservedFailure(BodyFailureCode::Stale, identity.account_revision)
            } else {
                FlightOutcome::Ready
            };
            let (tx, rx) = watch::channel(Some(outcome));
            drop(tx);
            let metrics = BodyMetrics::new(
                &identity.account_id,
                &identity.message_id,
                backend,
                diagnostic_mode,
                started,
            );
            drop(flights);
            drop(service);
            metrics.emit(&shared, BodyFetchOutcome::Skipped, None, None);
            return Ok(Some((rx, false)));
        }
        if let Some(other_id) = flights.messages.interruptible(&identity) {
            interrupt_prefetch(&mut service, &mut flights, &other_id)?;
        }
        if cached.is_some() || prior.is_some() {
            // Keep `messages.body_state = 'ready'` untouched until a fresh MIME
            // payload has been downloaded, parsed, and written to BlobStore.
            (None, true)
        } else {
            if !service.body_begin_force(&identity)? {
                service.body_reset(&identity)?;
                if !service.body_begin_force(&identity)? {
                    return Err(stale());
                }
            }
            (None, false)
        }
    } else {
        let upgrading_partial = (repair.is_some() && cached.is_some())
            || (matches!(
                mode,
                ReadMode::Full | ReadMode::Backup | ReadMode::Offline { .. }
            ) && cached.as_ref().is_some_and(|body| body.is_partial));
        if matches!(
            mode,
            ReadMode::Full | ReadMode::Backup | ReadMode::Offline { .. }
        ) && repair.is_none()
            && (cached.is_none() || upgrading_partial)
            && !service.body_can_fetch_remote(&identity)?
        {
            if cached.is_none()
                && service
                    .email_summary(id)
                    .ok()
                    .is_some_and(|summary| summary.body_state == BodyState::Failed)
            {
                return Err(AppError::new(ErrorCode::BodyFetchFailed));
            }
            return Err(AppError::new(ErrorCode::BodyNotCached));
        }
        if cached
            .as_ref()
            .is_some_and(|body| body.sanitizer_version == SANITIZER_VERSION && !upgrading_partial)
        {
            let (tx, rx) = watch::channel(Some(FlightOutcome::Ready));
            drop(tx);
            if mode == ReadMode::Foreground {
                let metrics = BodyMetrics::new(
                    &identity.account_id,
                    &identity.message_id,
                    backend,
                    diagnostic_mode,
                    started,
                );
                drop(flights);
                drop(service);
                metrics.emit(&shared, BodyFetchOutcome::CacheHit, None, None);
            }
            return Ok(Some((rx, false)));
        }
        if cached.is_none() && !service.body_can_fetch_remote(&identity)? {
            // Permanent/stale failures (`tooLarge`, `corrupt`, `stale`, `parse`), non-linked
            // messages (`detached`, `local_only`), and backends without on-demand
            // body downloads never trigger a network retry.
            let (tx, rx) = watch::channel(Some(FlightOutcome::Ready));
            drop(tx);
            if mode == ReadMode::Foreground {
                let metrics = BodyMetrics::new(
                    &identity.account_id,
                    &identity.message_id,
                    backend,
                    diagnostic_mode,
                    started,
                );
                drop(flights);
                drop(service);
                metrics.emit(&shared, BodyFetchOutcome::Skipped, None, None);
            }
            return if prefetch {
                Ok(None)
            } else {
                Ok(Some((rx, false)))
            };
        }
        if !prefetch
            && !offline
            && dependency.is_none()
            && (cached.is_none() || upgrading_partial)
            && let Some(other_id) = flights.messages.interruptible(&identity)
        {
            interrupt_prefetch(&mut service, &mut flights, &other_id)?;
        }
        if upgrading_partial {
            // Reuse #546's `preserve_ready_cache` discipline so a failed full
            // upgrade leaves the readable partial cache untouched in SQLite.
            (None, true)
        } else {
            if cached.is_some() && !service.body_rebuild(&identity)? {
                return Err(stale());
            }
            if cached.is_none() && !service.body_begin(&identity)? {
                // Only a previous cancelled/panicked flight can leave fetching without
                // a registered worker. Repair it under both locks before restarting.
                service.body_reset(&identity)?;
                if !service.body_begin(&identity)? {
                    return Err(stale());
                }
            }
            (cached, false)
        }
    };
    let blobs = service.body_blobs();
    let gate = if run_cached.is_some() {
        shared.rebuild_gate.clone()
    } else {
        flights.account_gate(&identity.account_id)
    };
    let token = Token {
        id: Uuid::new_v4(),
        identity,
        prefetch,
        warm_only,
        force_reload,
        force_full,
        claim: if prior.is_some() {
            BodyClaim::Waiting
        } else if run_cached.is_some() {
            BodyClaim::Rebuilding
        } else if preserve_ready_cache {
            BodyClaim::Preserving
        } else {
            BodyClaim::Downloading
        },
        repair,
        content,
        offline: offline_pin.is_some(),
        backup,
        offline_pin: Arc::new(AtomicBool::new(offline_pin.unwrap_or(false))),
    };
    let (result, waiter) = watch::channel(None);
    let mut work_token = token.clone();
    let work_shared = shared.clone();
    let is_cached = run_cached.is_some();
    let mut metrics = BodyMetrics::new(
        &token.identity.account_id,
        &token.identity.message_id,
        backend,
        diagnostic_mode,
        started,
    );
    let interest = result.clone();
    let job = runtime.spawn(async move {
        let completion = Completion {
            shared: work_shared.clone(),
            token: work_token.clone(),
        };
        let work = async {
            if let Some(outcome) =
                wait_for_predecessors(&work_shared, &mut work_token, prior, dependency).await
            {
                return outcome;
            }
            run(
                work_shared.clone(),
                work_token.clone(),
                gate,
                blobs,
                run_cached,
                &mut metrics,
            )
            .await
        };
        // A rebuild withdrew the old rendering. Finish it even if the last
        // reader leaves, without polling an already closed channel in a loop.
        let outcome = if is_cached {
            work.await
        } else {
            run_while_observed(&work_shared, &completion.token, interest, work).await
        };
        let outcome = match outcome {
            FlightOutcome::Err(error)
                if work_token.claim != BodyClaim::Waiting
                    && matches!(
                        error.code,
                        ErrorCode::StorageUnavailable
                            | ErrorCode::StorageCorrupt
                            | ErrorCode::StorageIncompatible
                            | ErrorCode::Internal
                    ) =>
            {
                // A failed transaction must not leave an apparently live job.
                // If even this write fails, propagate the storage error rather
                // than pretending that the failed state was persisted.
                match fail(&work_shared, &work_token, BodyFailureCode::Storage).await {
                    FlightOutcome::Err(_) => FlightOutcome::Err(error),
                    recorded => recorded,
                }
            }
            outcome => outcome,
        };
        complete(&work_shared, &work_token, outcome);
        drop(completion);
    });
    flights.messages.insert(Flight {
        token,
        interruptible: !is_cached && (prefetch || offline),
        result,
        abort: job.abort_handle(),
    });
    Ok(Some((waiter, prefetch)))
}

async fn wait_for_predecessors(
    shared: &Arc<Shared>,
    token: &mut Token,
    prior: Option<Waiter>,
    dependency: Option<Waiter>,
) -> Option<FlightOutcome> {
    if let Some(prior) = prior {
        let _ = wait_for_body(prior).await;
        match with_flight(shared, token, |svc, flight| {
            let id = &flight.token.identity;
            let claim = if svc.body_cache(id)?.is_some() {
                BodyClaim::Preserving
            } else if svc.body_begin_force(id)? {
                BodyClaim::Downloading
            } else {
                return Err(stale());
            };
            flight.token.claim = claim;
            Ok(claim)
        })
        .await
        {
            Ok(claim) => token.claim = claim,
            Err(e) => return Some(FlightOutcome::Err(e)),
        }
    }
    if let Some(waiter) = dependency {
        let outcome = wait_for_body(waiter).await;
        if let FlightOutcome::RecordedFailure(code, revision)
        | FlightOutcome::PreservedFailure(code, revision) = outcome
            && revision == token.identity.account_revision
            && code != BodyFailureCode::Stale
        {
            let key = token.content.clone();
            if store(shared, token, move |svc, id| {
                Ok(svc
                    .storage()
                    .original_plan(id)?
                    .key
                    .map(|k| registry::DownloadKey(k, id.account_revision))
                    == key)
            })
            .await
                == Ok(true)
            {
                return Some(fail(shared, token, code).await);
            }
        }
    }
    None
}

async fn run_while_observed(
    shared: &Arc<Shared>,
    token: &Token,
    interest: watch::Sender<Option<FlightOutcome>>,
    work: impl std::future::Future<Output = FlightOutcome>,
) -> FlightOutcome {
    tokio::pin!(work);
    loop {
        tokio::select! {
            outcome = &mut work => return outcome,
            _ = interest.closed() => {
                if retire_unobserved(shared, token, interest.clone()).await {
                    return FlightOutcome::Err(stale());
                }
            }
        }
    }
}

// A new subscriber may arrive between closed() and obtaining the service
// lock. Test again and detach the old task atomically with registration.
async fn retire_unobserved(
    shared: &Arc<Shared>,
    token: &Token,
    interest: watch::Sender<Option<FlightOutcome>>,
) -> bool {
    let Some(service) = shared.service.upgrade() else {
        return true;
    };
    let shared = shared.clone();
    let task = token.id;
    tokio::task::spawn_blocking(move || {
        let mut service = crate::accounts::lock_service(&service);
        let Ok(mut flights) = shared.flights.lock() else {
            return true;
        };
        if interest.receiver_count() != 0 {
            return false;
        }
        if let Some(flight) = flights.messages.finish(task) {
            let _ = flight.release_claim(&mut service, &flight.token.identity);
        }
        true
    })
    .await
    .unwrap_or(true)
}

async fn wait_for_body(mut waiter: Waiter) -> FlightOutcome {
    loop {
        let result = waiter.borrow_and_update().clone();
        if let Some(result) = result {
            return result;
        }
        if waiter.changed().await.is_err() {
            return FlightOutcome::Err(internal());
        }
    }
}

fn interrupt_prefetch(service: &mut AccountService, flights: &mut Flights, id: &str) -> Outcome {
    if let Some(flight) = flights.messages.remove(id) {
        flight.abort.abort();
        flight
            .result
            .send_replace(Some(FlightOutcome::Err(AppError::new(ErrorCode::Conflict))));
        flight.release_claim(service, &flight.token.identity)?;
    }
    Ok(())
}

/// Cancels interruptible neighbor prefetches and unjoined window-only offline
/// flights belonging to `account_id`. Caller holds `service` then `flights`.
/// Returns `true` when an active offline worker for `account_id` was woken.
fn cancel_account_window_flights(
    service: &mut AccountService,
    flights: &mut Flights,
    account_id: &str,
) -> Result<bool, AppError> {
    if let Some((_, abort)) = flights.prefetch_accounts.remove(account_id) {
        abort.abort();
    }
    flights.prefetch_skipped.remove(account_id);
    let prefetch_ids: Vec<_> = flights
        .messages
        .iter()
        .filter(|(_, flight)| {
            flight.token.identity.account_id == account_id
                && flight.interruptible
                && flight.token.prefetch
        })
        .map(|(id, _)| id.clone())
        .collect();
    for id in prefetch_ids {
        interrupt_prefetch(service, flights, &id)?;
    }
    // Cancel only unjoined window-only offline flights. Any flight joined by a
    // foreground reader (`!flight.interruptible`) keeps running so reading
    // never fails.
    let window_ids: Vec<_> = flights
        .messages
        .iter()
        .filter(|(_, flight)| {
            flight.token.identity.account_id == account_id
                && flight.token.offline
                && !flight.token.offline_pin.load(Ordering::SeqCst)
        })
        .map(|(id, _)| id.clone())
        .collect();
    for id in window_ids {
        if let Some(flight) = flights.messages.get(&id)
            && !flight.interruptible
        {
            flight.token.offline_pin.store(false, Ordering::SeqCst);
            continue;
        }
        if let Some(flight) = flights.messages.remove(&id) {
            flight.abort.abort();
            flight
                .result
                .send_replace(Some(FlightOutcome::Err(AppError::new(ErrorCode::Conflict))));
            flight.release_claim(service, &flight.token.identity)?;
        }
    }
    if let Some(worker) = flights.offline_workers.get(account_id) {
        worker.dirty.store(true, Ordering::SeqCst);
        worker.wake.notify_one();
        Ok(true)
    } else {
        Ok(false)
    }
}

async fn store<T: Send + 'static>(
    shared: &Arc<Shared>,
    token: &Token,
    action: impl FnOnce(&mut AccountService, &BodyIdentity) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    with_flight(shared, token, move |service, flight| {
        action(service, &flight.token.identity)
    })
    .await
}

async fn with_flight<T: Send + 'static>(
    shared: &Arc<Shared>,
    token: &Token,
    action: impl FnOnce(&mut AccountService, &mut Flight) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    // Upgrade before handing off, so a closing core counts this reference.
    let service = shared.service.upgrade().ok_or_else(internal)?;
    let shared = shared.clone();
    let task = token.id;
    tokio::task::spawn_blocking(move || {
        let mut service = crate::accounts::lock_service(&service);
        let mut flights = shared.flights.lock().map_err(|_| internal())?;
        let flight = flights.messages.task_mut(task).ok_or_else(stale)?;
        if !service.body_current(&flight.token.identity)? {
            return Err(stale());
        }
        action(&mut service, flight)
    })
    .await
    .map_err(|_| internal())?
}

fn is_per_message_prefetch_failure(code: BodyFailureCode) -> bool {
    matches!(
        code,
        BodyFailureCode::TooLarge
            | BodyFailureCode::Stale
            | BodyFailureCode::Protocol
            | BodyFailureCode::Corrupt
            | BodyFailureCode::Parse
    )
}

async fn fail(shared: &Arc<Shared>, token: &Token, code: BodyFailureCode) -> FlightOutcome {
    if token.prefetch {
        if let Err(error) = store(shared, token, move |service, identity| {
            service.body_prefetch_failed(identity, code)
        })
        .await
        {
            return FlightOutcome::Err(error);
        }
        if is_per_message_prefetch_failure(code) {
            if let Ok(mut flights) = shared.flights.lock() {
                let skipped = flights
                    .prefetch_skipped
                    .entry(token.identity.account_id.clone())
                    .or_default();
                if skipped.len() >= PREFETCH_SKIPPED_CAP {
                    skipped.clear();
                }
                skipped.insert(token.identity.message_id.clone());
            }
            return FlightOutcome::PrefetchSkipped;
        }
        return FlightOutcome::PrefetchAborted;
    }
    if token.claim == BodyClaim::Preserving {
        if token.offline
            && matches!(
                code,
                BodyFailureCode::TooLarge | BodyFailureCode::Corrupt | BodyFailureCode::Stale
            )
            && let Err(error) = store(shared, token, move |service, identity| {
                service.body_offline_skip(identity, code)?;
                Ok(())
            })
            .await
        {
            return FlightOutcome::Err(error);
        }
        return FlightOutcome::PreservedFailure(code, token.identity.account_revision);
    }
    match store(shared, token, move |service, identity| {
        if service.body_fail(identity, code)? {
            Ok(())
        } else {
            Err(stale())
        }
    })
    .await
    {
        Ok(()) => FlightOutcome::RecordedFailure(code, token.identity.account_revision),
        Err(error) => FlightOutcome::Err(error),
    }
}

async fn fail_and_emit(
    shared: &Arc<Shared>,
    token: &Token,
    code: BodyFailureCode,
    stage: BodyFetchStage,
    metrics: &BodyMetrics,
) -> FlightOutcome {
    let result = fail(shared, token, code).await;
    let outcome = if code == BodyFailureCode::Stale {
        BodyFetchOutcome::Stale
    } else {
        BodyFetchOutcome::Failed
    };
    metrics.emit(shared, outcome, Some(stage), Some(code));
    result
}

async fn run(
    shared: Arc<Shared>,
    token: Token,
    gate: Arc<Semaphore>,
    blobs: BlobStore,
    cached: Option<CachedBody>,
    metrics: &mut BodyMetrics,
) -> FlightOutcome {
    let queue_started = Instant::now();
    let Ok(_permit) = gate.acquire_owned().await else {
        return FlightOutcome::Err(internal());
    };
    metrics.queue_wait = queue_started.elapsed();
    // A queued prefetch can become unnecessary while waiting for its
    // account gate. Do not create a second cache for a newly published copy.
    if shared.managed_storage
        && !token.force_reload
        && !token.backup
        && token.repair.is_none()
        && token.claim != BodyClaim::Rebuilding
    {
        let downloading = token.claim == BodyClaim::Downloading;
        match store(&shared, &token, move |service, identity| {
            if service
                .storage()
                .linked_copy(&identity.message_id)?
                .is_none()
            {
                return Ok(false);
            }
            if downloading {
                service.body_reset(identity)?;
            }
            Ok(true)
        })
        .await
        {
            Ok(true) => return FlightOutcome::Ready,
            Err(e) => return FlightOutcome::Err(e),
            Ok(false) => {}
        }
    }
    let lookup = cached.is_none() && !token.force_reload && token.repair.is_none();
    let mut expected = token.repair.clone();
    if token.force_reload && token.force_full && token.repair.is_none() {
        match store(&shared, &token, |svc, id| {
            let plan = svc.storage().original_plan(id)?;
            Ok(plan.key.and(plan.local.map(|o| o.raw)))
        })
        .await
        {
            Ok(raw) => expected = raw,
            Err(e) => return FlightOutcome::Err(e),
        }
    }
    // Re-select once if GC or a move retired the borrowed reference while
    // we were rendering. Continued churn falls back to the requested position.
    for _ in 0..2 {
        let sibling = match store(&shared, &token, move |service, identity| {
            if !lookup {
                return Ok(None);
            }
            Ok(service
                .storage()
                .original_plan(identity)?
                .local
                .filter(|o| o.position.id != identity.message_id))
        })
        .await
        {
            Ok(o) => o,
            Err(e) => return FlightOutcome::Err(e),
        };
        let local = cached
            .as_ref()
            .map(|c| (c.raw.clone(), c.authoritative, c.is_partial))
            .or_else(|| sibling.as_ref().map(|o| (o.raw.clone(), false, false)));
        let Some((reference, authoritative, is_partial)) = local else {
            break;
        };
        let process_started = Instant::now();
        let message_id = token.identity.message_id.clone();
        let reader = blobs.clone();
        let borrowing = sibling.is_some();
        let Ok(updated) = tokio::task::spawn_blocking(move || {
            let bytes = if borrowing {
                reader.read_for_reuse(&reference)
            } else {
                reader.read(&reference).map(Some)
            };
            let Some(raw) = bytes.map_err(|_| {
                (
                    if authoritative {
                        BodyFailureCode::Corrupt
                    } else {
                        BodyFailureCode::Storage
                    },
                    BodyFetchStage::Store,
                )
            })?
            else {
                return Ok(None);
            };
            let rendered =
                render_stored_catching_panic(&raw, &message_id, is_partial).map_err(|_| {
                    (
                        if authoritative {
                            BodyFailureCode::Corrupt
                        } else {
                            BodyFailureCode::Parse
                        },
                        BodyFetchStage::Render,
                    )
                })?;
            Ok::<_, (BodyFailureCode, BodyFetchStage)>(Some((reference, rendered)))
        })
        .await
        else {
            return FlightOutcome::Err(internal());
        };
        let updated = match updated {
            Ok(Some(updated)) => updated,
            Ok(None) => {
                expected = sibling.map(|o| o.raw);
                break;
            }
            Err((code, stage)) => {
                metrics.process = process_started.elapsed();
                return fail_and_emit(&shared, &token, code, stage, metrics).await;
            }
        };
        #[cfg(test)]
        if sibling.is_some()
            && let Some(hook) = shared.before_reuse.lock().unwrap().take()
        {
            hook();
        }
        let pin_offline = token.offline.then(|| token.offline_pin.clone());
        let committed = store(&shared, &token, move |service, identity| {
            if sibling.is_some() && service.storage().original_plan(identity)?.local != sibling {
                return Ok(false);
            }
            if service.body_commit_download(
                identity,
                &updated.0,
                &updated.1,
                is_partial,
                pin_offline
                    .as_ref()
                    .is_some_and(|pin| pin.load(Ordering::SeqCst)),
            )? {
                Ok(true)
            } else {
                Err(stale())
            }
        })
        .await;
        metrics.process = process_started.elapsed();
        return match committed {
            Ok(false) => continue,
            Ok(true) => {
                clear_offline_quarantined_for_message(
                    &shared,
                    &token.identity.account_id,
                    &token.identity.message_id,
                );
                metrics.emit(&shared, BodyFetchOutcome::Rebuilt, None, None);
                if !token.offline && !token.prefetch && !token.backup {
                    wake_offline_hook(&shared, &token.identity.account_id);
                }
                FlightOutcome::Ready
            }
            Err(error) if error.code == ErrorCode::NotFound => {
                metrics.emit(
                    &shared,
                    BodyFetchOutcome::Stale,
                    Some(BodyFetchStage::Store),
                    Some(BodyFailureCode::Stale),
                );
                FlightOutcome::Err(error)
            }
            Err(error) => FlightOutcome::Err(error),
        };
    }
    // A message above the whole-message bound cannot be downloaded in one
    // piece. Resolve the backend first so EWS/Graph record permanent `tooLarge`
    // immediately while IMAP can still read via BODYSTRUCTURE partial plans
    // (and full/offline requests skip without poisoning unread `missing` rows).
    let oversize = token
        .identity
        .size
        .is_some_and(|size| size > MAX_MESSAGE_BYTES as u64);
    enum DirectReadPlan {
        Ews(
            crate::accounts::sync_plan::EwsPlan,
            crate::storage::ews::EwsItem,
        ),
        Graph(
            crate::accounts::sync_plan::GraphPlan,
            crate::storage::graph::GraphItemRecord,
        ),
        Imap,
    }
    let source = (
        token.identity.account_id.clone(),
        token.identity.mailbox_source_id.clone(),
    );
    let limited = shared.flights.lock().is_ok_and(|mut f| {
        f.backoff
            .retain(|_, (start, delay)| start.elapsed() < *delay);
        f.backoff.contains_key(&source)
    });
    let limited = if !limited && shared.managed_storage && !token.backup {
        let background = token.prefetch || token.offline;
        match store(&shared, &token, move |s, m| {
            let db = &s.storage().db;
            if background {
                Ok(crate::storage::backup::scheduler::blocked(
                    db,
                    &m.account_id,
                    &m.mailbox_source_id,
                )?
                .is_some())
            } else {
                Ok(crate::storage::backup::scheduler::limit(
                    db,
                    &m.account_id,
                    &m.mailbox_source_id,
                )?
                .is_some())
            }
        })
        .await
        {
            Ok(value) => value,
            Err(e) => return FlightOutcome::Err(e),
        }
    } else {
        limited
    };
    if limited {
        return fail_and_emit(
            &shared,
            &token,
            BodyFailureCode::Network,
            BodyFetchStage::Plan,
            metrics,
        )
        .await;
    }
    let direct = match store(&shared, &token, |service, identity| {
        if let Some((plan, item)) = match service.ews_read_plan(identity) {
            Ok(found) => found,
            Err(error) => return Ok(Err(error)),
        } {
            return Ok(Ok(DirectReadPlan::Ews(plan, item)));
        }
        if let Some((plan, item)) = match service.graph_read_plan(identity) {
            Ok(found) => found,
            Err(error) => return Ok(Err(error)),
        } {
            return Ok(Ok(DirectReadPlan::Graph(plan, item)));
        }
        Ok(Ok(DirectReadPlan::Imap))
    })
    .await
    {
        Ok(direct) => direct,
        Err(error) => return FlightOutcome::Err(error),
    };
    let mut progress = ProgressReporter::new(&shared, &token);
    let mut transport = crate::mail::MimeAttempt::default();
    let fetched = match direct {
        Ok(DirectReadPlan::Ews(plan, item)) => {
            if oversize {
                return fail_and_emit(
                    &shared,
                    &token,
                    BodyFailureCode::TooLarge,
                    BodyFetchStage::Plan,
                    metrics,
                )
                .await;
            }
            let limit = if token.prefetch {
                PREFETCH_MAX_BYTES
            } else {
                MAX_MESSAGE_BYTES
            };
            let timeouts = token
                .prefetch
                .then_some((PREFETCH_CONNECT_TIMEOUT, PREFETCH_FETCH_TIMEOUT));
            let mut result = Err(ImapError::Protocol("body fetch did not run".into()));
            let attempts = if token.prefetch {
                1
            } else {
                MAX_BODY_FETCH_ATTEMPTS
            };
            for attempt in 1..=attempts {
                metrics.attempts = attempt;
                let transfer_started = Instant::now();
                result = fetch_ews(&shared, &plan, &item, limit, timeouts, &mut transport).await;
                metrics.transfer += transfer_started.elapsed();
                if transport.retry_after.is_some() {
                    break;
                }
                if result.is_ok() || attempt == attempts || !result.as_ref().is_err_and(retryable) {
                    break;
                }
                retry_pause(attempt, token.id).await;
                if let Err(error) = store(&shared, &token, |_, _| Ok(())).await {
                    return FlightOutcome::Err(error);
                }
            }
            result.map(|raw| raw.map(complete_body))
        }
        Ok(DirectReadPlan::Graph(plan, item)) => {
            if oversize {
                return fail_and_emit(
                    &shared,
                    &token,
                    BodyFailureCode::TooLarge,
                    BodyFetchStage::Plan,
                    metrics,
                )
                .await;
            }
            let limit = if token.prefetch {
                PREFETCH_MAX_BYTES
            } else {
                MAX_MESSAGE_BYTES
            };
            let timeouts = token
                .prefetch
                .then_some((PREFETCH_CONNECT_TIMEOUT, PREFETCH_FETCH_TIMEOUT));
            let mut result = Err(ImapError::Protocol("body fetch did not run".into()));
            let attempts = if token.prefetch {
                1
            } else {
                MAX_BODY_FETCH_ATTEMPTS
            };
            let mut kept = KeptConnection {
                connection: take_idle_http(&shared, &token.identity),
                ..KeptConnection::default()
            };
            for attempt in 1..=attempts {
                metrics.attempts = attempt;
                let connected = kept.connect;
                let started = Instant::now();
                result = super::graph::fetch_mime_bounded(
                    &plan,
                    &item,
                    limit,
                    timeouts,
                    &mut kept,
                    &mut transport,
                )
                .await;
                metrics.transfer += started.elapsed().saturating_sub(kept.connect - connected);
                if transport.retry_after.is_some() {
                    break;
                }
                if std::mem::take(&mut transport.refresh_auth) && attempt == 1 && attempt < attempts
                {
                    continue;
                }
                if result.is_ok() || attempt == attempts || !result.as_ref().is_err_and(retryable) {
                    break;
                }
                retry_pause(attempt, token.id).await;
                if let Err(error) = store(&shared, &token, |_, _| Ok(())).await {
                    return FlightOutcome::Err(error);
                }
            }
            metrics.connect = kept.connect;
            metrics.session_reused = kept.reused;
            if let Some(connection) = kept.connection {
                park_http(&shared, &token, connection);
            }
            result.map(|raw| raw.map(complete_body))
        }
        Err(error) => {
            return fail_and_emit(
                &shared,
                &token,
                plan_failure(error),
                BodyFetchStage::Plan,
                metrics,
            )
            .await;
        }
        Ok(DirectReadPlan::Imap) => {
            if oversize && token.force_full {
                if token.claim == BodyClaim::Preserving {
                    return fail_and_emit(
                        &shared,
                        &token,
                        BodyFailureCode::TooLarge,
                        BodyFetchStage::Plan,
                        metrics,
                    )
                    .await;
                }
                // An unopened oversize IMAP message cannot be downloaded whole,
                // but foreground reading can still try BODYSTRUCTURE partial
                // reading: reset `body_state` back to `missing` (and mark
                // `offline_failure` for background offline queues) instead of
                // poisoning `body_state = 'failed'`.
                let is_offline = token.offline;
                let reset = store(&shared, &token, move |service, identity| {
                    let changed = if is_offline {
                        service.body_reset_with_offline_skip(identity, BodyFailureCode::TooLarge)?
                    } else {
                        service.body_reset(identity)?
                    };
                    if changed { Ok(()) } else { Err(stale()) }
                })
                .await;
                return match reset {
                    Ok(()) => {
                        metrics.emit(
                            &shared,
                            BodyFetchOutcome::Failed,
                            Some(BodyFetchStage::Plan),
                            Some(BodyFailureCode::TooLarge),
                        );
                        FlightOutcome::PreservedFailure(
                            BodyFailureCode::TooLarge,
                            token.identity.account_revision,
                        )
                    }
                    Err(error) => FlightOutcome::Err(error),
                };
            }
            let plan = match store(&shared, &token, |service, identity| {
                Ok(service.sync_plan(&identity.account_id))
            })
            .await
            {
                Ok(plan) => plan,
                Err(error) => return FlightOutcome::Err(error),
            };
            let plan = match plan {
                Ok(plan) => plan,
                Err(error) => {
                    return fail_and_emit(
                        &shared,
                        &token,
                        plan_failure(error),
                        BodyFetchStage::Plan,
                        metrics,
                    )
                    .await;
                }
            };
            let imap_fetched =
                match fetch_imap_body(&shared, &token, &plan, metrics, &mut progress).await {
                    Ok(fetched) => fetched,
                    Err(error) => return FlightOutcome::Err(error),
                };
            match imap_fetched {
                Ok(ImapBodyFetch::Body(body)) => Ok(body),
                Ok(ImapBodyFetch::WarmSessionUnavailable) => {
                    if let Err(error) = store(&shared, &token, |service, identity| {
                        service.body_reset(identity)
                    })
                    .await
                    {
                        return FlightOutcome::Err(error);
                    }
                    return FlightOutcome::PrefetchAborted;
                }
                Err(error) => Err(error),
            }
        }
    };
    if let Some(delay) = transport.retry_after {
        if (token.backup || shared.managed_storage)
            && let Err(e) = store(&shared, &token, move |s, m| {
                crate::storage::backup::scheduler::record_limit(
                    &s.storage().db,
                    &m.account_id,
                    &m.mailbox_source_id,
                    delay,
                )
            })
            .await
        {
            return FlightOutcome::Err(e);
        }
        if let Ok(mut f) = shared.flights.lock() {
            f.backoff.insert(source, (Instant::now(), delay));
        }
        return fail_and_emit(
            &shared,
            &token,
            BodyFailureCode::Network,
            BodyFetchStage::Fetch,
            metrics,
        )
        .await;
    }
    let body = match fetched {
        Ok(Some(raw)) => raw,
        Ok(None) => {
            return fail_and_emit(
                &shared,
                &token,
                BodyFailureCode::Stale,
                BodyFetchStage::Fetch,
                metrics,
            )
            .await;
        }
        Err(error) => {
            let stage = if metrics.transfer.is_zero() {
                BodyFetchStage::Connect
            } else {
                BodyFetchStage::Fetch
            };
            return fail_and_emit(&shared, &token, imap_failure(error), stage, metrics).await;
        }
    };
    metrics.bytes_received = body.bytes_received;
    let is_partial = body.is_partial;
    let raw = body.raw;
    let process_started = Instant::now();
    let message_id = token.identity.message_id.clone();
    let service = shared.service.clone();
    let identity = token.identity.clone();
    let Ok(prepared) = tokio::task::spawn_blocking(move || {
        let rendered = render_stored_catching_panic(&raw, &message_id, is_partial)
            .map(Some)
            .or_else(|error| {
                if !is_partial
                    && !raw.is_empty()
                    && raw.len() <= MAX_MESSAGE_BYTES
                    && !matches!(error, render::RenderError::TooLarge)
                    && let Some(service) = service.upgrade()
                    && crate::accounts::lock_service(&service)
                        .storage()
                        .wants_unparsed(&identity)
                        .unwrap_or(false)
                {
                    return Ok(None);
                }
                Err(error)
            })
            .map_err(|error| match error {
                render::RenderError::TooLarge => {
                    (BodyFailureCode::TooLarge, BodyFetchStage::Render)
                }
                _ => (BodyFailureCode::Parse, BodyFetchStage::Render),
            })?;
        if is_partial && expected.is_some() {
            return Err((BodyFailureCode::Corrupt, BodyFetchStage::Store));
        }
        let blob = blobs.put_download(&raw, expected.as_ref()).map_err(|e| {
            (
                if e.code == ErrorCode::Conflict {
                    BodyFailureCode::Corrupt
                } else {
                    BodyFailureCode::Storage
                },
                BodyFetchStage::Store,
            )
        })?;
        Ok::<_, (BodyFailureCode, BodyFetchStage)>((blob, rendered))
    })
    .await
    else {
        return FlightOutcome::Err(internal());
    };
    match prepared {
        Ok((blob, None)) => {
            let held = store(&shared, &token, move |svc, id| {
                svc.storage_mut().hold_unparsed(id, &blob)
            })
            .await;
            metrics.process = process_started.elapsed();
            if let Err(error) = held {
                return FlightOutcome::Err(error);
            }
            fail_and_emit(
                &shared,
                &token,
                BodyFailureCode::Parse,
                BodyFetchStage::Render,
                metrics,
            )
            .await
        }
        Ok((blob, Some(rendered))) => {
            let pin_offline = token.offline.then(|| token.offline_pin.clone());
            match store(&shared, &token, move |service, identity| {
                if service.body_commit_download(
                    identity,
                    &blob,
                    &rendered,
                    is_partial,
                    pin_offline
                        .as_ref()
                        .is_some_and(|pin| pin.load(Ordering::SeqCst)),
                )? {
                    Ok(())
                } else {
                    Err(stale())
                }
            })
            .await
            {
                Ok(()) => {
                    clear_offline_quarantined_for_message(
                        &shared,
                        &token.identity.account_id,
                        &token.identity.message_id,
                    );
                    metrics.process = process_started.elapsed();
                    progress.finish(
                        body.bytes_received,
                        token.claim == BodyClaim::Preserving && !is_partial,
                    );
                    metrics.emit(
                        &shared,
                        if is_partial {
                            BodyFetchOutcome::PartialDownloaded
                        } else {
                            BodyFetchOutcome::Downloaded
                        },
                        None,
                        None,
                    );
                    if !token.offline && !token.prefetch && !token.backup {
                        wake_offline_hook(&shared, &token.identity.account_id);
                    }
                    FlightOutcome::Ready
                }
                Err(error) if error.code == ErrorCode::NotFound => {
                    metrics.process = process_started.elapsed();
                    metrics.emit(
                        &shared,
                        BodyFetchOutcome::Stale,
                        Some(BodyFetchStage::Store),
                        Some(BodyFailureCode::Stale),
                    );
                    FlightOutcome::Err(error)
                }
                Err(error) => FlightOutcome::Err(error),
            }
        }
        Err((code, stage)) => {
            if code == BodyFailureCode::Corrupt
                && token.force_reload
                && let Err(e) = store(&shared, &token, |svc, id| {
                    svc.storage_mut().isolate_original(id)
                })
                .await
            {
                return FlightOutcome::Err(e);
            }
            metrics.process = process_started.elapsed();
            fail_and_emit(&shared, &token, code, stage, metrics).await
        }
    }
}

fn catch_render_panic(
    op: impl FnOnce() -> Result<render::Rendered, render::RenderError>,
) -> Result<render::Rendered, render::RenderError> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(op)) {
        Ok(result) => result,
        Err(_) => Err(render::RenderError::Protocol),
    }
}

pub(crate) fn render_stored_catching_panic(
    raw: &[u8],
    message_id: &str,
    is_partial: bool,
) -> Result<render::Rendered, render::RenderError> {
    catch_render_panic(|| render::render_stored(raw, message_id, is_partial))
}

fn clear_offline_quarantined_for_message(shared: &Shared, account_id: &str, message_id: &str) {
    if let Ok(mut flights) = shared.flights.lock()
        && let Some(entries) = flights.offline_quarantined.get_mut(account_id)
    {
        entries.remove(message_id);
        if entries.is_empty() {
            flights.offline_quarantined.remove(account_id);
        }
    }
}

fn complete_body(raw: Vec<u8>) -> imap::FetchedBody {
    imap::FetchedBody {
        bytes_received: raw.len() as u64,
        raw,
        is_partial: false,
    }
}

enum ImapBodyFetch {
    Body(Option<imap::FetchedBody>),
    WarmSessionUnavailable,
}

async fn fetch_imap_body(
    shared: &Arc<Shared>,
    token: &Token,
    plan: &crate::accounts::sync_plan::SyncPlan,
    metrics: &mut BodyMetrics,
    progress: &mut ProgressReporter,
) -> Result<Result<ImapBodyFetch, ImapError>, AppError> {
    let identity = &token.identity;
    let mut force_full = token.force_full;
    let (idle, timing) = {
        let mut flights = shared.flights.lock().map_err(|_| internal())?;
        let timing = flights.timing;
        if token.warm_only
            && !flights
                .idle_sessions
                .get(&identity.account_id)
                .is_some_and(|idle| idle.selected_matches(identity, timing.idle_ttl))
        {
            return Ok(Ok(ImapBodyFetch::WarmSessionUnavailable));
        }
        // Taking the connection out also ends its keep-alive task.
        let idle = flights
            .idle_sessions
            .remove(&identity.account_id)
            .filter(|idle| {
                idle.matches_account(identity, timing.idle_ttl) && idle.session.is_body_reusable()
            });
        (idle, timing)
    };
    let limit = if token.prefetch {
        PREFETCH_MAX_BYTES
    } else {
        MAX_MESSAGE_BYTES
    };
    // A connection that has not answered for a while may have died without
    // notice (sleep, network change). A short NOOP finds out, instead of a body
    // fetch waiting for its full timeout on a dead socket.
    let idle = match idle {
        Some(mut idle) if idle.last_alive.elapsed() >= timing.probe_after => {
            let started = Instant::now();
            let alive = idle
                .session
                .body_keepalive(timing.probe_timeout)
                .await
                .is_ok()
                && idle.session.is_body_reusable();
            metrics.connect += started.elapsed();
            alive.then_some(idle)
        }
        idle => idle,
    };
    if let Some(mut idle) = idle {
        let reused_selected = idle.selected.as_ref().is_some_and(|(name, validity)| {
            name == &identity.remote_name && *validity == identity.uid_validity
        });
        metrics.attempts += 1;
        progress.reset_attempt();
        let mut outcome =
            fetch_selected(&mut idle, token, force_full, limit, metrics, progress).await;
        let mut reexamined = false;
        if matches!(outcome, Ok(None)) && reused_selected && idle.session.is_body_reusable() {
            // `fetch_selected` skipped `EXAMINE` because `idle.selected` matched
            // a previous snapshot of this folder. On IMAP servers whose read-only
            // `EXAMINE` view does not expose newly arrived/appended UIDs until
            // refreshed, `UID FETCH` returns `OK` with no data (`Ok(None)`).
            // Re-run `EXAMINE` once before treating `None` as a missing UID.
            idle.selected = None;
            reexamined = true;
            metrics.attempts += 1;
            progress.reset_attempt();
            outcome = fetch_selected(&mut idle, token, force_full, limit, metrics, progress).await;
        }
        match outcome {
            Ok(Some(body)) => {
                metrics.session_reused = true;
                if idle.session.is_body_reusable() {
                    cache_idle_session(shared, token, idle);
                }
                return Ok(Ok(ImapBodyFetch::Body(Some(body))));
            }
            Ok(None) => {
                if reused_selected && !reexamined {
                    // The initial empty `UID FETCH` left the socket non-reusable,
                    // so we could not re-`EXAMINE` on it: fall back to a fresh
                    // session (or abort warm-only neighbor prefetch) rather than
                    // recording a false permanent `stale` failure.
                    if token.warm_only {
                        return Ok(Ok(ImapBodyFetch::WarmSessionUnavailable));
                    }
                } else {
                    metrics.session_reused = true;
                    if idle.session.is_body_reusable() {
                        cache_idle_session(shared, token, idle);
                    }
                    return Ok(Ok(ImapBodyFetch::Body(None)));
                }
            }
            Err(imap::ContentFetchError::FallbackFreshSession) => {
                if token.warm_only {
                    return Ok(Ok(ImapBodyFetch::WarmSessionUnavailable));
                }
                // Never reuse or run BODY.PEEK[] fallback on an un-drained socket.
                force_full = true;
            }
            Err(imap::ContentFetchError::Imap(error)) => {
                if token.warm_only || !retryable_imap(&error, plan) {
                    return Ok(Err(error));
                }
                // A peer may close an idle session without notice. Try a fresh
                // connection immediately, preserving the bounded foreground budget.
            }
        }
    }
    if token.warm_only {
        return Ok(Ok(ImapBodyFetch::WarmSessionUnavailable));
    }
    let max_attempts = if token.prefetch {
        1
    } else {
        MAX_BODY_FETCH_ATTEMPTS
    };
    let mut attempt = 1u32;
    let mut fallback_reconnected = force_full != token.force_full;
    loop {
        store(shared, token, |_, _| Ok(())).await?;
        metrics.attempts += 1;
        progress.reset_attempt();
        let started = Instant::now();
        let connected = if token.prefetch {
            tokio::time::timeout(
                PREFETCH_CONNECT_TIMEOUT,
                connect(shared, plan, SignInFor::Background),
            )
            .await
            .unwrap_or(Err(ImapError::Timeout))
        } else {
            let who = if token.offline || token.backup {
                SignInFor::Background
            } else {
                SignInFor::User
            };
            connect(shared, plan, who).await
        };
        metrics.connect += started.elapsed();
        let error = match connected {
            Ok(session) => {
                let mut idle = IdleBodySession {
                    mailbox_source_id: identity.mailbox_source_id.clone(),
                    account_revision: identity.account_revision,
                    selected: None,
                    last_used: Instant::now(),
                    last_alive: Instant::now(),
                    session,
                };
                match fetch_selected(&mut idle, token, force_full, limit, metrics, progress).await {
                    Ok(body) => {
                        if idle.session.is_body_reusable() {
                            cache_idle_session(shared, token, idle);
                        }
                        return Ok(Ok(ImapBodyFetch::Body(body)));
                    }
                    Err(imap::ContentFetchError::FallbackFreshSession) => {
                        if !force_full && !fallback_reconnected {
                            force_full = true;
                            fallback_reconnected = true;
                            continue;
                        }
                        ImapError::Protocol("partial body fallback failed".into())
                    }
                    Err(imap::ContentFetchError::Imap(error)) => error,
                }
            }
            Err(error) => error,
        };
        if attempt >= max_attempts || !retryable_imap(&error, plan) {
            return Ok(Err(error));
        }
        retry_pause(attempt, token.id).await;
        attempt += 1;
    }
}

async fn fetch_selected(
    idle: &mut IdleBodySession,
    token: &Token,
    force_full: bool,
    limit: usize,
    metrics: &mut BodyMetrics,
    progress: &mut ProgressReporter,
) -> Result<Option<imap::FetchedBody>, imap::ContentFetchError> {
    let identity = &token.identity;
    let mut phase_started = Instant::now();
    let mut in_transfer = false;
    let fetch = async {
        if !idle.selected.as_ref().is_some_and(|(name, validity)| {
            name == &identity.remote_name && *validity == identity.uid_validity
        }) {
            let mailbox = idle.session.examine(&identity.remote_name).await;
            metrics.connect += phase_started.elapsed();
            let validity = mailbox.map_err(imap::ContentFetchError::Imap)?.uid_validity;
            idle.selected = Some((identity.remote_name.clone(), validity));
            if validity != identity.uid_validity {
                return Ok(None);
            }
            phase_started = Instant::now();
        }
        in_transfer = true;
        let result = if token.prefetch {
            idle.session
                .fetch_message_limited_reusing(identity.uid, identity.size, limit)
                .await
                .map_err(imap::ContentFetchError::Imap)
                .map(|raw| raw.map(complete_body))
        } else {
            let has_events = progress.events.is_some();
            let sink = has_events.then_some(progress as imap::BodyProgressSink<'_>);
            idle.session
                .fetch_message_content_reusing_with_progress(
                    identity.uid,
                    identity.size,
                    identity.has_attachment,
                    force_full,
                    sink,
                )
                .await
        };
        metrics.transfer += phase_started.elapsed();
        in_transfer = false;
        result
    };
    if token.prefetch {
        match tokio::time::timeout(PREFETCH_FETCH_TIMEOUT, fetch).await {
            Ok(result) => result,
            Err(_) => {
                if in_transfer {
                    metrics.transfer += phase_started.elapsed();
                } else {
                    metrics.connect += phase_started.elapsed();
                }
                Err(imap::ContentFetchError::Imap(ImapError::Timeout))
            }
        }
    } else {
        fetch.await
    }
}

fn cache_idle_session(shared: &Arc<Shared>, token: &Token, mut idle: IdleBodySession) {
    let Ok(mut flights) = shared.flights.lock() else {
        return;
    };
    if !flights.messages.owns(token.id) {
        return;
    }
    let now = Instant::now();
    idle.last_used = now;
    idle.last_alive = now;
    let account = token.identity.account_id.clone();
    flights.idle_sessions.insert(account.clone(), idle);
    // A fresh task looks after the newly parked connection; whatever task
    // looked after an earlier one is stopped.
    let task = Uuid::new_v4();
    let job = tokio::spawn(keep_alive(Arc::downgrade(shared), account.clone(), task));
    if let Some((_, previous)) = flights
        .session_tasks
        .insert(account, (task, job.abort_handle()))
    {
        previous.abort();
    }
}

/// Takes the account's parked Graph connection out for a download, which also
/// ends the task that would have closed it.
fn take_idle_http(shared: &Shared, identity: &BodyIdentity) -> Option<HttpConnection> {
    let mut flights = shared.flights.lock().ok()?;
    let ttl = flights.timing.idle_ttl;
    let idle = flights.idle_http.remove(&identity.account_id)?;
    flights.stop_session_task(&identity.account_id);
    (idle.mailbox_source_id == identity.mailbox_source_id
        && idle.account_revision == identity.account_revision
        && idle.last_used.elapsed() < ttl)
        .then_some(idle.connection)
}

fn park_http(shared: &Arc<Shared>, token: &Token, connection: HttpConnection) {
    let Ok(mut flights) = shared.flights.lock() else {
        return;
    };
    if !flights.messages.owns(token.id) {
        return;
    }
    let account = token.identity.account_id.clone();
    let task = Uuid::new_v4();
    let job = tokio::spawn(close_idle_http(
        Arc::downgrade(shared),
        account.clone(),
        task,
        flights.timing.idle_ttl,
    ));
    flights.stop_session_task(&account);
    flights
        .session_tasks
        .insert(account.clone(), (task, job.abort_handle()));
    flights.idle_http.insert(
        account,
        IdleHttpConnection::new(&token.identity, connection),
    );
}

/// Closes the account's parked Graph connection once its idle lifetime ends.
/// HTTP has no NOOP to keep it alive or test it with; a download that finds it
/// closed or silent opens a new one (`send_streaming_kept`).
async fn close_idle_http(shared: Weak<Shared>, account: String, task: Uuid, ttl: Duration) {
    tokio::time::sleep(ttl).await;
    if let Some(shared) = shared.upgrade()
        && let Ok(mut flights) = shared.flights.lock()
        && flights.owns_session_task(&account, task)
    {
        flights.idle_http.remove(&account);
        flights.release_session_task(&account, task);
    }
}

/// Looks after the account's parked body connection until it expires, dies or
/// is taken by a download. Every `keepalive` it sends NOOP while holding the
/// account's download gate, so a download that arrives meanwhile waits for one
/// round trip and then reuses the connection instead of opening another.
async fn keep_alive(shared: Weak<Shared>, account: String, task: Uuid) {
    let mut gate_busy = false;
    loop {
        let wait = {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let Ok(mut flights) = shared.flights.lock() else {
                return;
            };
            if !flights.owns_session_task(&account, task) {
                return;
            }
            let timing = flights.timing;
            let Some(idle) = flights.idle_sessions.get(&account) else {
                // A download took the connection; it parks a new one, if any,
                // with a task of its own.
                flights.release_session_task(&account, task);
                return;
            };
            let used = idle.last_used.elapsed();
            if used >= timing.idle_ttl {
                flights.idle_sessions.remove(&account);
                flights.release_session_task(&account, task);
                return;
            }
            let due = timing.keepalive.saturating_sub(idle.last_alive.elapsed());
            let due = if gate_busy {
                due.max(timing.keepalive.min(Duration::from_secs(1)))
            } else {
                due
            };
            due.min(timing.idle_ttl - used)
        };
        gate_busy = false;
        tokio::time::sleep(wait).await;
        let taken = {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let Ok(mut flights) = shared.flights.lock() else {
                return;
            };
            if !flights.owns_session_task(&account, task) {
                return;
            }
            let timing = flights.timing;
            let Some(idle) = flights.idle_sessions.get(&account) else {
                flights.release_session_task(&account, task);
                return;
            };
            if idle.last_used.elapsed() >= timing.idle_ttl {
                flights.idle_sessions.remove(&account);
                flights.release_session_task(&account, task);
                return;
            }
            if idle.last_alive.elapsed() < timing.keepalive {
                None
            } else if let Ok(permit) = flights.account_gate(&account).try_acquire_owned() {
                flights
                    .idle_sessions
                    .remove(&account)
                    .map(|idle| (idle, permit, timing.probe_timeout))
            } else {
                // A download is starting and will take the connection.
                gate_busy = true;
                None
            }
        };
        let Some((mut idle, permit, limit)) = taken else {
            continue;
        };
        let alive =
            idle.session.body_keepalive(limit).await.is_ok() && idle.session.is_body_reusable();
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let Ok(mut flights) = shared.flights.lock() else {
            return;
        };
        if !flights.owns_session_task(&account, task) {
            return;
        }
        if !alive || flights.idle_sessions.contains_key(&account) {
            flights.release_session_task(&account, task);
            return;
        }
        idle.last_alive = Instant::now();
        flights.idle_sessions.insert(account.clone(), idle);
        drop(flights);
        drop(permit);
    }
}

impl BodyManager {
    /// Opens and parks a body connection ahead of a likely download: the
    /// message itself still needs its body, or one next to it in its folder
    /// does. Returns at once and never downloads anything. Does nothing when the
    /// account already has a parked connection, a download or a warm-up, and
    /// for accounts that read bodies over neither IMAP nor Microsoft Graph.
    pub(crate) fn warm_session(&self, email_id: String) {
        let shared = self.shared.clone();
        let runtime = self.runtime.clone();
        self.runtime.spawn_blocking(move || {
            let _ = begin_warm(&shared, &runtime, &email_id);
        });
    }
}

fn begin_warm(shared: &Arc<Shared>, runtime: &Handle, id: &str) -> Outcome {
    let service = shared.service.upgrade().ok_or_else(internal)?;
    let service = crate::accounts::lock_service(&service);
    let identity = service.body_identity(id)?;
    let backend = service.account_backend(&identity.account_id)?;
    if !matches!(backend, MailBackend::ImapSmtp | MailBackend::Graph) {
        return Ok(());
    }
    let account = identity.account_id.clone();
    let occupied = |flights: &Flights| {
        flights.session_tasks.contains_key(&account)
            || flights.idle_sessions.contains_key(&account)
            || flights.idle_http.contains_key(&account)
            || flights.messages.values().any(|flight| {
                flight.token.claim != BodyClaim::Rebuilding
                    && flight.token.identity.account_id == account
            })
    };
    {
        let mut flights = shared.flights.lock().map_err(|_| internal())?;
        // A connection the server has closed since must not keep a new one away.
        if flights
            .idle_http
            .get(&account)
            .is_some_and(|idle| idle.connection.is_closed())
        {
            flights.close_idle(&account);
        }
        if occupied(&flights) {
            return Ok(());
        }
    }
    if !service.body_can_fetch_remote(&identity)? && service.body_prefetch_neighbors(id)?.is_empty()
    {
        return Ok(());
    }
    enum WarmPlan {
        Imap(crate::accounts::sync_plan::SyncPlan),
        Graph(crate::accounts::sync_plan::GraphPlan),
    }
    let plan = if backend == MailBackend::Graph {
        service
            .graph_plan(&account)
            .map(|plan| plan.map(WarmPlan::Graph))
    } else {
        service
            .sync_plan(&account)
            .map(|plan| Some(WarmPlan::Imap(plan)))
    };
    let Ok(Some(plan)) = plan else {
        return Ok(());
    };
    let mut flights = shared.flights.lock().map_err(|_| internal())?;
    if occupied(&flights) {
        return Ok(());
    }
    let gate = flights.account_gate(&account);
    let task = Uuid::new_v4();
    let shared = Arc::downgrade(shared);
    let job = match plan {
        WarmPlan::Imap(plan) => runtime.spawn(warm(shared, identity, plan, gate, task)),
        WarmPlan::Graph(plan) => runtime.spawn(warm_http(shared, identity, plan, gate, task)),
    };
    flights
        .session_tasks
        .insert(account, (task, job.abort_handle()));
    Ok(())
}

/// Connects and EXAMINEs the message's folder while holding the account's
/// download gate, so a download that starts meanwhile waits and then reuses
/// the connection. The connection is parked only while this task is still the
/// registered one; it then stays to keep the connection alive.
async fn warm(
    shared: Weak<Shared>,
    identity: BodyIdentity,
    plan: crate::accounts::sync_plan::SyncPlan,
    gate: Arc<Semaphore>,
    task: Uuid,
) {
    let account = identity.account_id.clone();
    let opened = match gate.try_acquire_owned() {
        Ok(permit) => open_warm_session(&shared, &identity, &plan)
            .await
            .map(|idle| (idle, permit)),
        Err(_) => None,
    };
    {
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let Ok(mut flights) = shared.flights.lock() else {
            return;
        };
        if !flights.owns_session_task(&account, task) {
            return;
        }
        match opened {
            Some((mut idle, permit)) if !flights.idle_sessions.contains_key(&account) => {
                let now = Instant::now();
                idle.last_used = now;
                idle.last_alive = now;
                flights.idle_sessions.insert(account.clone(), idle);
                drop(flights);
                drop(permit);
            }
            _ => {
                flights.release_session_task(&account, task);
                return;
            }
        }
    }
    keep_alive(shared, account, task).await;
}

/// [`warm`] for Microsoft Graph: opens the connection and sends nothing on it.
async fn warm_http(
    shared: Weak<Shared>,
    identity: BodyIdentity,
    plan: crate::accounts::sync_plan::GraphPlan,
    gate: Arc<Semaphore>,
    task: Uuid,
) {
    let account = identity.account_id.clone();
    let opened = match gate.try_acquire_owned() {
        Ok(permit) => tokio::time::timeout(
            PREFETCH_CONNECT_TIMEOUT,
            HttpConnection::open(&plan.base_url, &plan.route),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .map(|connection| (connection, permit)),
        Err(_) => None,
    };
    let ttl = {
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let Ok(mut flights) = shared.flights.lock() else {
            return;
        };
        if !flights.owns_session_task(&account, task) {
            return;
        }
        let Some((connection, _permit)) = opened else {
            flights.release_session_task(&account, task);
            return;
        };
        flights.idle_http.insert(
            account.clone(),
            IdleHttpConnection::new(&identity, connection),
        );
        flights.timing.idle_ttl
    };
    close_idle_http(shared, account, task, ttl).await;
}

async fn open_warm_session(
    shared: &Weak<Shared>,
    identity: &BodyIdentity,
    plan: &crate::accounts::sync_plan::SyncPlan,
) -> Option<IdleBodySession> {
    let session = {
        let shared = shared.upgrade()?;
        tokio::time::timeout(
            PREFETCH_CONNECT_TIMEOUT,
            connect(&shared, plan, SignInFor::Background),
        )
        .await
        .ok()?
        .ok()?
    };
    let now = Instant::now();
    let mut idle = IdleBodySession {
        mailbox_source_id: identity.mailbox_source_id.clone(),
        account_revision: identity.account_revision,
        selected: None,
        last_used: now,
        last_alive: now,
        session,
    };
    let mailbox = tokio::time::timeout(
        PREFETCH_FETCH_TIMEOUT,
        idle.session.examine(&identity.remote_name),
    )
    .await
    .ok()?
    .ok()?;
    idle.selected = Some((identity.remote_name.clone(), mailbox.uid_validity));
    idle.session.is_body_reusable().then_some(idle)
}

async fn fetch_ews(
    shared: &Shared,
    plan: &crate::accounts::sync_plan::EwsPlan,
    item: &crate::storage::ews::EwsItem,
    limit: usize,
    timeouts: Option<(Duration, Duration)>,
    attempt: &mut crate::mail::MimeAttempt,
) -> Result<Option<Vec<u8>>, ImapError> {
    #[cfg(test)]
    {
        let fetcher = shared.ews_fetcher.lock().ok().and_then(|slot| slot.clone());
        if let Some(fetcher) = fetcher {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            fetcher
                .send((limit, sender))
                .map_err(|_| ImapError::Protocol("test ews fetcher stopped".into()))?;
            let result = match timeouts {
                Some((_, fetch_timeout)) => tokio::time::timeout(fetch_timeout, receiver)
                    .await
                    .map_err(|_| ImapError::Timeout)?,
                None => receiver.await,
            };
            return result.map_err(|_| ImapError::Protocol("test ews fetcher stopped".into()))?;
        }
    }
    let _ = shared;
    super::ews::fetch_mime_bounded(plan, item, limit, timeouts, attempt).await
}

fn retryable(error: &ImapError) -> bool {
    match error {
        ImapError::Timeout
        | ImapError::OAuthRejected
        | ImapError::ServerBusy
        | ImapError::Protocol(_) => true,
        ImapError::Net(error) => {
            !matches!(error, crate::net::NetError::Certificate(_)) && !error.is_tls_incompatible()
        }
        _ => false,
    }
}

/// [`retryable`] on a connection of its own. Pointless while the server limits
/// sign-ins; a refusal for too many connections is worth another try, because
/// the sync worker gives its connection up as soon as it learns of one.
fn retryable_imap(error: &ImapError, plan: &crate::accounts::sync_plan::SyncPlan) -> bool {
    retryable(error) && !(matches!(error, ImapError::ServerBusy) && plan.sign_in.paused())
}

async fn retry_pause(attempt: u32, token_id: Uuid) {
    let index = attempt.saturating_sub(1) as usize;
    let seed = (token_id.as_u128() as u64).wrapping_add(u64::from(attempt) * 31);
    #[cfg(test)]
    let delay_ms = [10_u64, 25].get(index).copied().unwrap_or(25) + (seed % 5);
    #[cfg(not(test))]
    let delay_ms = [80_u64, 200].get(index).copied().unwrap_or(200) + (seed % 40);
    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
}

async fn connect(
    shared: &Shared,
    plan: &crate::accounts::sync_plan::SyncPlan,
    who: SignInFor,
) -> Result<imap::Session, ImapError> {
    #[cfg(test)]
    {
        let connector = shared.connector.lock().ok().and_then(|slot| slot.clone());
        if let Some(connector) = connector {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            connector
                .send(sender)
                .map_err(|_| ImapError::Protocol("test connector stopped".into()))?;
            return receiver
                .await
                .map_err(|_| ImapError::Protocol("test connector stopped".into()))?;
        }
    }
    super::diagnostics::open_body_session(
        plan,
        who,
        ImapLoginChannel::Body,
        shared.diagnostics.clone(),
    )
    .await
}

fn complete(shared: &Shared, token: &Token, result: FlightOutcome) {
    if let Ok(mut flights) = shared.flights.lock()
        && let Some(flight) = flights.messages.finish(token.id)
    {
        flight.result.send_replace(Some(result));
    }
}

/// Also settles waiters if a worker panics. On explicit cancellation restart has
/// already removed the token, so this cannot finish or reset a replacement task.
struct Completion {
    shared: Arc<Shared>,
    token: Token,
}

impl Drop for Completion {
    fn drop(&mut self) {
        complete(&self.shared, &self.token, FlightOutcome::Err(internal()));
    }
}

/// One deferred attachment stub of a cached partial body, resolved enough to
/// read its MIME section from the server.
struct DeferredAttachmentRead {
    identity: BodyIdentity,
    deferred: render::DeferredAttachment,
    plan: crate::accounts::sync_plan::SyncPlan,
}

struct DecodingAttachmentSink<'a> {
    decoder: render::DeferredSectionDecoder,
    sink: &'a mut dyn crate::app::AttachmentSink,
    decoded: Vec<u8>,
    emitted: bool,
}

impl crate::app::AttachmentSink for DecodingAttachmentSink<'_> {
    fn on_chunk<'a>(
        &'a mut self,
        chunk: &'a [u8],
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AppError>> + Send + 'a>>
    {
        Box::pin(async move {
            self.decoder.decode_chunk(chunk, &mut self.decoded)?;
            if !self.decoded.is_empty() {
                self.emitted = true;
                self.sink.on_chunk(&self.decoded).await?;
            }
            Ok(())
        })
    }
}

async fn read_deferred_section_streaming(
    session: &mut imap::Session,
    read: &DeferredAttachmentRead,
    sink: &mut dyn crate::app::AttachmentSink,
) -> Result<(), imap::SectionStreamError> {
    let mailbox = session
        .examine(&read.identity.remote_name)
        .await
        .map_err(imap::SectionStreamError::Imap)?;
    if mailbox.uid_validity != read.identity.uid_validity {
        return Err(imap::SectionStreamError::Imap(ImapError::Protocol(
            "folder generation changed".into(),
        )));
    }
    session
        .fetch_section_streaming(
            read.identity.uid,
            &read.deferred.section,
            read.deferred.size,
            sink,
        )
        .await
}

async fn read_deferred_section(
    session: &mut imap::Session,
    read: &DeferredAttachmentRead,
) -> Result<Vec<u8>, ImapError> {
    let mailbox = session.examine(&read.identity.remote_name).await?;
    if mailbox.uid_validity != read.identity.uid_validity {
        return Err(ImapError::Protocol("folder generation changed".into()));
    }
    session
        .fetch_section(
            read.identity.uid,
            &read.deferred.section,
            read.deferred.size,
        )
        .await?
        .ok_or_else(|| ImapError::Protocol("attachment section vanished".into()))
}

fn plan_error(error: PlanError) -> AppError {
    match error {
        PlanError::Account(error) => error,
        PlanError::CredentialMissing => AppError::new(ErrorCode::CredentialMissing),
        PlanError::CredentialUntrusted => AppError::new(ErrorCode::CredentialUntrusted),
    }
}

fn body_failure_error(code: BodyFailureCode) -> AppError {
    let error_code = match code {
        BodyFailureCode::Authentication => ErrorCode::Authentication,
        BodyFailureCode::ProviderPolicy => ErrorCode::ProviderPolicy,
        BodyFailureCode::Network => ErrorCode::Network,
        BodyFailureCode::Storage => ErrorCode::StorageUnavailable,
        BodyFailureCode::TooLarge
        | BodyFailureCode::Corrupt
        | BodyFailureCode::Parse
        | BodyFailureCode::Stale
        | BodyFailureCode::Protocol => ErrorCode::BodyFetchFailed,
    };
    AppError::new(error_code)
}

fn plan_failure(error: PlanError) -> BodyFailureCode {
    match error {
        PlanError::CredentialMissing | PlanError::CredentialUntrusted => {
            BodyFailureCode::Authentication
        }
        PlanError::Account(error) => match error.code {
            ErrorCode::SecretStoreLocked
            | ErrorCode::SecretStoreUnavailable
            | ErrorCode::SecretMissing => BodyFailureCode::Authentication,
            ErrorCode::NotFound | ErrorCode::Conflict => BodyFailureCode::Stale,
            _ => BodyFailureCode::Storage,
        },
    }
}

fn imap_failure(error: ImapError) -> BodyFailureCode {
    match error {
        ImapError::TooLarge => BodyFailureCode::TooLarge,
        ImapError::Authentication(_) | ImapError::SignInRequired => BodyFailureCode::Authentication,
        // Transient server refusal when the OAuth grant itself is still usable.
        ImapError::OAuthRejected => BodyFailureCode::Protocol,
        ImapError::ProviderPolicy => BodyFailureCode::ProviderPolicy,
        // The account cannot be reached for now; the message is not at fault.
        ImapError::Net(_) | ImapError::Timeout | ImapError::ServerBusy => BodyFailureCode::Network,
        _ => BodyFailureCode::Protocol,
    }
}

#[cfg(test)]
pub(crate) mod tests;
