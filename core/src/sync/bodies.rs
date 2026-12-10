//! On-demand body work is independent of periodic header synchronization.
//! All short database operations acquire service before flights. Cancellation
//! removes the flight under those same locks, including for queued blocking work.
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use tokio::{
    runtime::Handle,
    sync::{Semaphore, watch},
    task::AbortHandle,
};
use uuid::Uuid;

use crate::{
    AppError, ErrorCode,
    accounts::{AccountService, sync_plan::PlanError},
    imap::{self, ImapError},
    mail::{
        BodyFailureCode, BodyState, EmailDetail, EmailListQuery, FolderRole,
        render::{self, MAX_MESSAGE_BYTES, SANITIZER_VERSION},
    },
    storage::bodies::{BlobStore, BodyIdentity, CachedBody},
};

type Outcome = Result<(), AppError>;
type Waiter = watch::Receiver<Option<FlightOutcome>>;
const PREFETCH_INBOX_LIMIT: u32 = 20;
const PREFETCH_MAX_BYTES: usize = 1024 * 1024;
const PREFETCH_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PREFETCH_FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const PREFETCH_NOTIFY_BATCH: usize = 4;
const PREFETCH_SKIPPED_CAP: usize = 256;
#[cfg(not(test))]
const PREFETCH_PACE: Duration = Duration::from_millis(250);
#[cfg(test)]
const PREFETCH_PACE: Duration = Duration::ZERO;

#[derive(Clone)]
enum FlightOutcome {
    Ready,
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
    CachedOnly,
    Prefetch,
}

#[derive(Clone)]
struct Token {
    id: Uuid,
    identity: BodyIdentity,
    prefetch: bool,
}

struct Flight {
    token: Token,
    cached: bool,
    interruptible: bool,
    result: watch::Sender<Option<FlightOutcome>>,
    abort: AbortHandle,
}

#[derive(Default)]
struct Flights {
    messages: HashMap<String, Flight>,
    accounts: HashMap<String, Arc<Semaphore>>,
    prefetch_enabled: bool,
    prefetch_settings_revision: u64,
    prefetch_accounts: HashMap<String, (Uuid, AbortHandle)>,
    prefetch_skipped: HashMap<String, HashSet<String>>,
}

struct Shared {
    service: Weak<Mutex<AccountService>>,
    flights: Mutex<Flights>,
    #[cfg(test)]
    connector: Mutex<Option<TestConnector>>,
    #[cfg(test)]
    ews_fetcher: Mutex<Option<TestEwsFetcher>>,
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

impl BodyManager {
    #[cfg(test)]
    pub(crate) fn set_test_connector(&self, connector: TestConnector) {
        *self.shared.connector.lock().unwrap() = Some(connector);
    }

    #[cfg(test)]
    pub(crate) fn set_test_ews_fetcher(&self, fetcher: TestEwsFetcher) {
        *self.shared.ews_fetcher.lock().unwrap() = Some(fetcher);
    }

    pub(crate) fn new(service: &Arc<Mutex<AccountService>>, runtime: Handle) -> Self {
        Self {
            shared: Arc::new(Shared {
                service: Arc::downgrade(service),
                flights: Mutex::new(Flights::default()),
                #[cfg(test)]
                connector: Mutex::new(None),
                #[cfg(test)]
                ews_fetcher: Mutex::new(None),
            }),
            runtime,
        }
    }

    pub(crate) async fn fetch(&self, id: String) -> Result<EmailDetail, AppError> {
        let (waiter, prefetched) = self
            .register(id.clone(), ReadMode::Foreground)
            .await?
            .ok_or_else(stale)?;
        match wait_for_body(waiter).await {
            FlightOutcome::Ready => {}
            FlightOutcome::PrefetchSkipped | FlightOutcome::PrefetchAborted if prefetched => {
                // A speculative request has a smaller byte and time budget. The
                // reader gets its normal download when that budget proved too small.
                let (waiter, _) = self
                    .register(id.clone(), ReadMode::Foreground)
                    .await?
                    .ok_or_else(stale)?;
                match wait_for_body(waiter).await {
                    FlightOutcome::Ready => {}
                    FlightOutcome::Err(error) => return Err(error),
                    FlightOutcome::PrefetchSkipped | FlightOutcome::PrefetchAborted => {
                        return Err(internal());
                    }
                }
            }
            FlightOutcome::Err(error) => return Err(error),
            FlightOutcome::PrefetchSkipped | FlightOutcome::PrefetchAborted => {
                return Err(internal());
            }
        }
        // Upgrade before handing off, so a closing core counts this reference.
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        self.runtime
            .spawn_blocking(move || {
                let read = crate::accounts::lock_service(&service).prepare_email_read(&id)?;
                Ok(read.finish())
            })
            .await
            .map_err(|_| internal())?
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

    /// Protocol reads can rebuild an older sanitizer result but never start a
    /// missing message's network download merely because a URL was requested.
    pub(crate) async fn refresh(&self, id: String) -> Outcome {
        let (waiter, _) = self
            .register(id, ReadMode::CachedOnly)
            .await?
            .ok_or_else(stale)?;
        match wait_for_body(waiter).await {
            FlightOutcome::Ready => Ok(()),
            FlightOutcome::Err(error) => Err(error),
            FlightOutcome::PrefetchSkipped | FlightOutcome::PrefetchAborted => Err(stale()),
        }
    }

    async fn register(
        &self,
        id: String,
        mode: ReadMode,
    ) -> Result<Option<(Waiter, bool)>, AppError> {
        let shared = self.shared.clone();
        let runtime = self.runtime.clone();
        self.runtime
            .spawn_blocking(move || register(shared, runtime, &id, mode))
            .await
            .map_err(|_| internal())?
    }

    pub(crate) fn set_prefetch_enabled(
        &self,
        enabled: bool,
        revision: u64,
    ) -> Result<bool, AppError> {
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let mut service = crate::accounts::lock_service(&service);
        let mut flights = self.shared.flights.lock().map_err(|_| internal())?;
        if revision < flights.prefetch_settings_revision {
            return Ok(false);
        }
        flights.prefetch_settings_revision = revision;
        let changed = flights.prefetch_enabled != enabled;
        flights.prefetch_enabled = enabled;
        if !enabled {
            for (_, (_, abort)) in flights.prefetch_accounts.drain() {
                abort.abort();
            }
            flights.prefetch_skipped.clear();
            let ids: Vec<_> = flights
                .messages
                .iter()
                .filter(|(_, flight)| flight.interruptible)
                .map(|(id, _)| id.clone())
                .collect();
            for id in ids {
                interrupt_prefetch(&mut service, &mut flights, &id)?;
            }
        }
        Ok(changed)
    }

    pub(crate) fn prefetch_inbox(
        self: &Arc<Self>,
        account_id: String,
        mut on_cached: impl FnMut(Vec<String>) + Send + 'static,
    ) {
        let Ok(mut flights) = self.shared.flights.lock() else {
            return;
        };
        if !flights.prefetch_enabled || flights.prefetch_accounts.contains_key(&account_id) {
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
            manager.prefetch_recent(&account, &mut on_cached).await;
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
        on_cached: &mut (impl FnMut(Vec<String>) + Send),
    ) {
        let Some(service) = self.shared.service.upgrade() else {
            return;
        };
        let account = account_id.to_owned();
        let candidates = self
            .runtime
            .spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                let info = service.get(&account)?;
                if !info
                    .connection
                    .backend()
                    .capabilities()
                    .supports_on_demand_body
                {
                    return Ok(Vec::new());
                }
                let recent = service.list_emails(&EmailListQuery {
                    account_ids: Some(vec![account]),
                    folder_role: Some(FolderRole::Inbox),
                    limit: Some(PREFETCH_INBOX_LIMIT),
                    ..EmailListQuery::default()
                })?;
                Ok::<_, AppError>(
                    recent
                        .items
                        .into_iter()
                        .filter(|row| row.body_state == BodyState::Missing)
                        .map(|row| row.id)
                        .collect(),
                )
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
            match self.register(id.clone(), ReadMode::Prefetch).await {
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
                        FlightOutcome::PrefetchAborted | FlightOutcome::Err(_) => break,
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
        flights.prefetch_skipped.remove(account_id);
        let ids: Vec<_> = flights
            .messages
            .iter()
            .filter(|(_, f)| f.token.identity.account_id == account_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut failure = None;
        for id in ids {
            let Some(flight) = flights.messages.remove(&id) else {
                continue;
            };
            flight.abort.abort();
            // The current identity may have a new revision. Reset only the
            // exact message registered by the removed old flight; a new flight
            // cannot begin while service and flights are held.
            match service.body_identity(&id) {
                Ok(identity) => {
                    if let Err(error) = service.body_reset(&identity) {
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
        flights.prefetch_skipped.remove(account_id);
        flights.messages.retain(|_, flight| {
            if flight.token.identity.account_id != account_id {
                return true;
            }
            flight.abort.abort();
            flight
                .result
                .send_replace(Some(FlightOutcome::Err(stale())));
            false
        });
    }
}

impl BodyManager {
    /// Stops every body download; the core is closing. Returns the stopped
    /// tasks so the caller can wait for them to finish.
    pub(crate) fn shutdown(&self) -> Vec<AbortHandle> {
        let mut stopped = Vec::new();
        if let Ok(mut flights) = self.shared.flights.lock() {
            flights.prefetch_enabled = false;
            flights.prefetch_skipped.clear();
            for (_, (_, abort)) in flights.prefetch_accounts.drain() {
                abort.abort();
                stopped.push(abort);
            }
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
) -> Result<Option<(Waiter, bool)>, AppError> {
    let service_arc = shared.service.upgrade().ok_or_else(internal)?;
    let mut service = crate::accounts::lock_service(&service_arc);
    let identity = service.body_identity(id)?;
    let mut flights = shared.flights.lock().map_err(|_| internal())?;
    let prefetch = mode == ReadMode::Prefetch;
    if prefetch {
        if !flights.prefetch_enabled
            || flights
                .messages
                .values()
                .any(|flight| flight.token.identity.account_id == identity.account_id)
        {
            return Err(AppError::new(ErrorCode::Conflict));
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
    } else if let Some(skipped) = flights.prefetch_skipped.get_mut(&identity.account_id) {
        skipped.remove(id);
    }
    if let Some(flight) = flights.messages.get_mut(id)
        && flight.token.identity.same_message(&identity)
    {
        if mode == ReadMode::CachedOnly && !flight.cached {
            return Err(stale());
        }
        flight.interruptible = false;
        return Ok(Some((flight.result.subscribe(), flight.token.prefetch)));
    }
    if let Some(flight) = flights.messages.remove(id) {
        flight.abort.abort();
        flight
            .result
            .send_replace(Some(FlightOutcome::Err(stale())));
        service.body_reset(&identity)?;
    }
    let cached = service.body_cache(&identity)?;
    if mode == ReadMode::CachedOnly && cached.is_none() {
        return Err(stale());
    }
    if prefetch && cached.is_some() {
        return Ok(None);
    }
    if cached
        .as_ref()
        .is_some_and(|body| body.sanitizer_version == SANITIZER_VERSION)
    {
        let (tx, rx) = watch::channel(Some(FlightOutcome::Ready));
        drop(tx);
        return Ok(Some((rx, false)));
    }
    if cached.is_none() && !service.body_can_fetch_remote(&identity)? {
        // Permanent/stale failures (`tooLarge`, `corrupt`, `stale`), non-linked
        // messages (`detached`, `local_only`), and backends without on-demand
        // body downloads never trigger a network retry.
        let (tx, rx) = watch::channel(Some(FlightOutcome::Ready));
        drop(tx);
        return if prefetch {
            Ok(None)
        } else {
            Ok(Some((rx, false)))
        };
    }
    if !prefetch
        && let Some(other_id) = flights
            .messages
            .iter()
            .find(|(_, flight)| {
                flight.interruptible && flight.token.identity.account_id == identity.account_id
            })
            .map(|(id, _)| id.clone())
    {
        interrupt_prefetch(&mut service, &mut flights, &other_id)?;
    }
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
    let blobs = service.body_blobs();
    let gate = flights
        .accounts
        .entry(identity.account_id.clone())
        .or_insert_with(|| Arc::new(Semaphore::new(1)))
        .clone();
    let token = Token {
        id: Uuid::new_v4(),
        identity,
        prefetch,
    };
    let (result, waiter) = watch::channel(None);
    let work_token = token.clone();
    let work_shared = shared.clone();
    let is_cached = cached.is_some();
    let job = runtime.spawn(async move {
        let completion = Completion {
            shared: work_shared.clone(),
            token: work_token.clone(),
        };
        let outcome = match run(work_shared.clone(), work_token.clone(), gate, blobs, cached).await
        {
            FlightOutcome::Err(error)
                if matches!(
                    error.code,
                    ErrorCode::StorageUnavailable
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
    flights.messages.insert(
        id.to_owned(),
        Flight {
            token,
            cached: is_cached,
            interruptible: prefetch,
            result,
            abort: job.abort_handle(),
        },
    );
    Ok(Some((waiter, prefetch)))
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
        service.body_reset(&flight.token.identity)?;
    }
    Ok(())
}

async fn store<T: Send + 'static>(
    shared: &Arc<Shared>,
    token: &Token,
    action: impl FnOnce(&mut AccountService, &BodyIdentity) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    // Upgrade before handing off, so a closing core counts this reference.
    let service = shared.service.upgrade().ok_or_else(internal)?;
    let shared = shared.clone();
    let token = token.clone();
    tokio::task::spawn_blocking(move || {
        let mut service = crate::accounts::lock_service(&service);
        let flights = shared.flights.lock().map_err(|_| internal())?;
        if flights
            .messages
            .get(&token.identity.message_id)
            .is_none_or(|flight| flight.token.id != token.id)
            || !service.body_current(&token.identity)?
        {
            return Err(stale());
        }
        action(&mut service, &token.identity)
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
    match store(shared, token, move |service, identity| {
        if service.body_fail(identity, code)? {
            Ok(())
        } else {
            Err(stale())
        }
    })
    .await
    {
        Ok(()) => FlightOutcome::Ready,
        Err(error) => FlightOutcome::Err(error),
    }
}

async fn run(
    shared: Arc<Shared>,
    token: Token,
    gate: Arc<Semaphore>,
    blobs: BlobStore,
    cached: Option<CachedBody>,
) -> FlightOutcome {
    let Ok(_permit) = gate.acquire_owned().await else {
        return FlightOutcome::Err(internal());
    };
    if let Err(error) = store(&shared, &token, |_, _| Ok(())).await {
        return FlightOutcome::Err(error);
    }
    if let Some(cached) = cached {
        let message_id = token.identity.message_id.clone();
        let authoritative = cached.authoritative;
        let Ok(updated) = tokio::task::spawn_blocking(move || {
            let raw = blobs.read(&cached.raw).map_err(|_| {
                if authoritative {
                    BodyFailureCode::Corrupt
                } else {
                    BodyFailureCode::Storage
                }
            })?;
            let rendered = render::render(&raw, &message_id).map_err(|_| {
                if authoritative {
                    BodyFailureCode::Corrupt
                } else {
                    BodyFailureCode::Protocol
                }
            })?;
            Ok::<_, BodyFailureCode>((cached.raw, rendered))
        })
        .await
        else {
            return FlightOutcome::Err(internal());
        };
        let updated = match updated {
            Ok(updated) => updated,
            Err(code) => return fail(&shared, &token, code).await,
        };
        return match store(&shared, &token, move |service, identity| {
            if service.body_commit(identity, &updated.0, &updated.1)? {
                Ok(())
            } else {
                Err(stale())
            }
        })
        .await
        {
            Ok(()) => FlightOutcome::Ready,
            Err(error) => FlightOutcome::Err(error),
        };
    }
    if token
        .identity
        .size
        .is_some_and(|size| size > MAX_MESSAGE_BYTES as u64)
    {
        return fail(&shared, &token, BodyFailureCode::TooLarge).await;
    }
    let ews = match store(&shared, &token, |service, identity| {
        Ok(service.ews_read_plan(identity))
    })
    .await
    {
        Ok(ews) => ews,
        Err(error) => return FlightOutcome::Err(error),
    };
    let fetched = match ews {
        Ok(Some((plan, item))) => {
            let limit = if token.prefetch {
                PREFETCH_MAX_BYTES
            } else {
                MAX_MESSAGE_BYTES
            };
            let timeouts = token
                .prefetch
                .then_some((PREFETCH_CONNECT_TIMEOUT, PREFETCH_FETCH_TIMEOUT));
            fetch_ews(&shared, &plan, &item, limit, timeouts).await
        }
        Err(error) => return fail(&shared, &token, plan_failure(error)).await,
        Ok(None) => {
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
                Err(error) => return fail(&shared, &token, plan_failure(error)).await,
            };
            if token.prefetch {
                let connected =
                    tokio::time::timeout(PREFETCH_CONNECT_TIMEOUT, connect(&shared, &plan))
                        .await
                        .unwrap_or(Err(ImapError::Timeout));
                match connected {
                    Ok(mut session) => tokio::time::timeout(PREFETCH_FETCH_TIMEOUT, async {
                        let mailbox = session.examine(&token.identity.remote_name).await?;
                        if mailbox.uid_validity != token.identity.uid_validity {
                            return Ok(None);
                        }
                        session
                            .fetch_message_limited(
                                token.identity.uid,
                                token.identity.size,
                                PREFETCH_MAX_BYTES,
                            )
                            .await
                    })
                    .await
                    .unwrap_or(Err(ImapError::Timeout)),
                    Err(error) => Err(error),
                }
            } else {
                async {
                    let mut session = connect(&shared, &plan).await?;
                    let mailbox = session.examine(&token.identity.remote_name).await?;
                    if mailbox.uid_validity != token.identity.uid_validity {
                        return Ok(None);
                    }
                    session
                        .fetch_message(token.identity.uid, token.identity.size)
                        .await
                }
                .await
            }
        }
    };
    let raw = match fetched {
        Ok(Some(raw)) => raw,
        Ok(None) => return fail(&shared, &token, BodyFailureCode::Stale).await,
        Err(error) => return fail(&shared, &token, imap_failure(error)).await,
    };
    let message_id = token.identity.message_id.clone();
    let Ok(prepared) = tokio::task::spawn_blocking(move || {
        let rendered = render::render(&raw, &message_id).map_err(|error| match error {
            render::RenderError::TooLarge => BodyFailureCode::TooLarge,
            _ => BodyFailureCode::Protocol,
        })?;
        let blob = blobs.put(&raw).map_err(|_| BodyFailureCode::Storage)?;
        Ok::<_, BodyFailureCode>((blob, rendered))
    })
    .await
    else {
        return FlightOutcome::Err(internal());
    };
    match prepared {
        Ok((blob, rendered)) => match store(&shared, &token, move |service, identity| {
            if service.body_commit(identity, &blob, &rendered)? {
                Ok(())
            } else {
                Err(stale())
            }
        })
        .await
        {
            Ok(()) => FlightOutcome::Ready,
            Err(error) => FlightOutcome::Err(error),
        },
        Err(code) => fail(&shared, &token, code).await,
    }
}

async fn fetch_ews(
    shared: &Shared,
    plan: &crate::accounts::sync_plan::EwsPlan,
    item: &crate::storage::ews::EwsItem,
    limit: usize,
    timeouts: Option<(Duration, Duration)>,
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
    super::ews::fetch_mime_bounded(plan, item, limit, timeouts).await
}

async fn connect(
    shared: &Shared,
    plan: &crate::accounts::sync_plan::SyncPlan,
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
    let _ = shared;
    imap::open_body_session(&plan.route, &plan.login).await
}

fn complete(shared: &Shared, token: &Token, result: FlightOutcome) {
    if let Ok(mut flights) = shared.flights.lock()
        && flights
            .messages
            .get(&token.identity.message_id)
            .is_some_and(|flight| flight.token.id == token.id)
        && let Some(flight) = flights.messages.remove(&token.identity.message_id)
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
        ImapError::Net(_) | ImapError::Timeout => BodyFailureCode::Network,
        _ => BodyFailureCode::Protocol,
    }
}

#[cfg(test)]
pub(crate) mod tests;
