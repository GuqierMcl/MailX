//! One task per account sends its queue, strictly one message at a time, each
//! on its own SMTP connection (sync and write-back never share it). The task
//! never holds the store lock across network I/O: it claims an item and builds
//! the login plan under the lock, talks to the server unlocked, and records the
//! result in a short transaction. The route and credentials are those of the
//! moment the attempt starts; the snapshot only fixes the content.
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, TryLockError, Weak};
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::runtime::Handle;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::Clock;
use super::schedule::{self, Transition};
use super::types::{OutboxChanged, OutboxError};
use crate::accounts::sync_plan::{EwsPlan, PlanError, SubmitPlan};
use crate::accounts::{AccountService, Next, SendAdmission};
use crate::error::{AppError, ErrorCode};
use crate::events::{CoreEvent, Events};
use crate::ews::{EwsClient, EwsError};
use crate::send::types::OutboxState;
use crate::smtp::{self, DataStarted, SmtpOutcome, Timeouts, TlsSource, plan_failure};
use crate::storage::outbox::{Changed, ClaimedJob};
use crate::sync::sign_in::SignInGates;

/// What tests replace: the clock, the SMTP time budgets and the trust store.
#[derive(Clone)]
pub(crate) struct SendConfig {
    pub clock: Clock,
    pub timeouts: Timeouts,
    pub tls: TlsSource,
}

impl Default for SendConfig {
    fn default() -> Self {
        Self {
            clock: Clock::System,
            timeouts: Timeouts::default(),
            tls: TlsSource::Platform,
        }
    }
}

pub(crate) struct Shared {
    service: Weak<Mutex<AccountService>>,
    events: Events,
    pub(crate) config: SendConfig,
    paused: AtomicBool,
    pub(crate) sign_ins: Arc<SignInGates>,
    /// Covers admission through the database commit and active send registration.
    gate: Mutex<()>,
    active: Arc<AtomicUsize>,
    /// Called with the account id when an SMTP server accepts a message.
    on_accepted: OnceLock<AcceptedHook>,
    /// Called once (`attempts == 1`) after the undo-send window closes for
    /// UI-initiated sends, while the draft row is still live.
    on_committed: OnceLock<CommittedHook>,
    /// Outbox item IDs queued by non-UI callers (`Mcp` / `Model`) so they never
    /// trigger UI auto-save-to-contacts even when sending a `DraftOrigin::User` draft.
    non_ui_outbox_ids: Mutex<HashSet<String>>,
}

type AcceptedHook = Box<dyn Fn(&str) + Send + Sync>;
type CommittedHook = Box<dyn Fn(&str) + Send + Sync>;

/// The async sender can finish while another account holds the claim lock.
struct ActiveSend(Arc<AtomicUsize>);

impl Drop for ActiveSend {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

impl Shared {
    fn paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    /// Check the pause under the gate, even if the worker passed its earlier
    /// check before waiting for storage. The guard lives through result storage.
    fn claim<T>(
        &self,
        take: impl FnOnce() -> Result<(T, bool), AppError>,
    ) -> Result<Option<(T, Option<ActiveSend>)>, AppError> {
        let _gate = self.gate.lock().unwrap_or_else(|error| error.into_inner());
        if self.paused() {
            return Ok(None);
        }
        let (value, sending) = take()?;
        let active = if sending {
            self.active.fetch_add(1, Ordering::Relaxed);
            Some(ActiveSend(self.active.clone()))
        } else {
            None
        };
        Ok(Some((value, active)))
    }

    pub(crate) fn announce(&self, changed: Vec<Changed>) {
        for change in changed {
            let account_id = change.item.account_id.clone();
            self.events
                .emit(&CoreEvent::Outbox(OutboxChanged::from(&change.item)));
            if let Some(draft) = change.draft {
                self.events.emit(&CoreEvent::DraftChanged(draft));
            }
            if !change.marked_source_emails.is_empty() {
                self.events.emit(&CoreEvent::MailStateChanged(
                    crate::events::MailStateChanged {
                        kind: crate::events::MailStateChangeKind::Flags,
                        source: crate::events::MailChangeSource::User,
                        account_ids: vec![account_id],
                        changed_count: u32::try_from(change.marked_source_emails.len())
                            .unwrap_or(u32::MAX),
                        email_ids: change.marked_source_emails,
                        undo_token: None,
                    },
                ));
            }
        }
    }
}

/// An account's task and the signal that wakes it.
struct Worker {
    task: JoinHandle<()>,
    send: Arc<Notify>,
    copy: Arc<Notify>,
}

impl Worker {
    fn wake(&self) {
        self.send.notify_one();
        self.copy.notify_one();
    }
}

pub(crate) struct OutboxManager {
    pub(crate) shared: Arc<Shared>,
    runtime: Handle,
    retired: Mutex<HashSet<String>>,
    workers: Mutex<HashMap<String, Worker>>,
}

impl OutboxManager {
    pub(crate) fn new(
        service: &Arc<Mutex<AccountService>>,
        runtime: Handle,
        events: Events,
        config: SendConfig,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                service: Arc::downgrade(service),
                events,
                config,
                sign_ins: crate::accounts::lock_service(service).sign_ins.clone(),
                paused: AtomicBool::new(false),
                gate: Mutex::new(()),
                active: Arc::default(),
                on_accepted: OnceLock::new(),
                on_committed: OnceLock::new(),
                non_ui_outbox_ids: Mutex::new(HashSet::new()),
            }),
            runtime,
            retired: Mutex::new(HashSet::new()),
            workers: Mutex::new(HashMap::new()),
        }
    }

    /// Registers the host-side reaction to an accepted send (post-accept Sent
    /// sync, sending.md section 9.6). Set once; a later call is ignored.
    pub(crate) fn on_accepted(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        let _ = self.shared.on_accepted.set(Box::new(hook));
    }

    /// Registers a reaction fired once when a UI-initiated send exits the
    /// undo-send window (`attempts == 1`), before delivery deletes the draft.
    pub(crate) fn on_committed(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        let _ = self.shared.on_committed.set(Box::new(hook));
    }

    /// Marks an outbox item as non-UI initiated (MCP / AI) so auto-save skips it.
    pub(crate) fn mark_non_ui(&self, outbox_id: &str) {
        self.shared
            .non_ui_outbox_ids
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(outbox_id.to_owned());
    }

    /// Stops new claims while an existing SMTP transaction and its result commit finish.
    pub(crate) fn begin_shutdown(&self) {
        self.shared.paused.store(true, Ordering::Release);
    }

    pub(crate) fn shutdown_idle(&self) -> bool {
        // An admitted claim may not have registered its active send yet.
        let _gate = match self.shared.gate.try_lock() {
            Ok(gate) => gate,
            Err(TryLockError::WouldBlock) => return false,
            Err(TryLockError::Poisoned(error)) => error.into_inner(),
        };
        self.shared.active.load(Ordering::Acquire) == 0
    }

    pub(crate) fn cancel_shutdown(&self) {
        self.shared.paused.store(false, Ordering::Release);
        if let Ok(workers) = self.workers.lock() {
            for worker in workers.values() {
                worker.wake();
            }
        }
    }

    pub(crate) fn now(&self) -> DateTime<Utc> {
        self.shared.config.clock.now()
    }

    /// Starts the account's worker if it is not running, else wakes it.
    pub(crate) fn start(&self, account_id: &str) {
        let Ok(retired) = self.retired.lock() else {
            return;
        };
        if retired.contains(account_id) {
            return;
        }
        let Ok(mut workers) = self.workers.lock() else {
            return;
        };
        if let Some(worker) = workers.get(account_id)
            && !worker.task.is_finished()
        {
            worker.wake();
            return;
        }
        let send = Arc::new(Notify::new());
        let copy = Arc::new(Notify::new());
        let sender = run(
            self.shared.clone(),
            account_id.to_owned(),
            send.clone(),
            copy.clone(),
        );
        let copier = copies::run(self.shared.clone(), account_id.to_owned(), copy.clone());
        let task = self.runtime.spawn(async move {
            tokio::join!(sender, copier);
        });
        workers.insert(account_id.to_owned(), Worker { task, send, copy });
    }

    /// Stops the account's worker without retiring the id, for an account that
    /// became receive-only: the same account may send again after a later
    /// connection change.
    pub(crate) fn stop(&self, account_id: &str) {
        if let Some(worker) = self
            .workers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id)
        {
            worker.task.abort();
        }
    }

    /// New item, cancel, retry now or account change: look at the queue again.
    pub(crate) fn wake(&self, account_id: &str) {
        self.start(account_id);
    }

    /// Deletion already committed under the same service lock as queue claims.
    /// Keep the id retired so a delayed wake cannot recreate its worker.
    pub(crate) fn retire(&self, account_id: &str) {
        let mut retired = self
            .retired
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        retired.insert(account_id.to_owned());
        if let Some(worker) = self
            .workers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id)
        {
            worker.task.abort();
        }
    }
}

impl OutboxManager {
    /// Stops every account's send task; the core is closing. Returns the
    /// stopped tasks so the caller can wait for them to finish.
    pub(crate) fn shutdown(&self) -> Vec<tokio::task::AbortHandle> {
        let mut stopped = Vec::new();
        if let Ok(mut workers) = self.workers.lock() {
            for (_, worker) in workers.drain() {
                worker.task.abort();
                stopped.push(worker.task.abort_handle());
            }
        }
        stopped
    }
}

impl Drop for OutboxManager {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(test)]
impl OutboxManager {
    /// Whether the account has a send or copy task running.
    pub(crate) fn has_worker(&self, account_id: &str) -> bool {
        self.workers
            .lock()
            .is_ok_and(|workers| workers.contains_key(account_id))
    }
}

async fn blocking<T: Send + 'static>(
    service: &Arc<Mutex<AccountService>>,
    work: impl FnOnce(&mut AccountService) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    let service = service.clone();
    tokio::task::spawn_blocking(move || {
        let mut service = crate::accounts::lock_service(&service);
        work(&mut service)
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::Internal))?
}

mod copies;

async fn run(shared: Arc<Shared>, account_id: String, wake: Arc<Notify>, copy_wake: Arc<Notify>) {
    let clock = shared.config.clock.clone();
    loop {
        let Some(service) = shared.service.upgrade() else {
            return;
        };
        if shared.paused() {
            // Quit is pending: no token refresh or outbox write until resumed.
            drop(service);
            wake.notified().await;
            continue;
        }
        let admission_id = account_id.clone();
        let admission_now = clock.now();
        let admission = blocking(&service, move |service| {
            service.oauth_send_admission(&admission_id, admission_now)
        })
        .await;
        let blocked = match admission {
            Ok(SendAdmission::NotRequired) => Ok((None, None)),
            Ok(SendAdmission::Independent(id)) => Ok((None, Some(id))),
            Ok(SendAdmission::Ready {
                revision,
                credential,
                route,
            }) => match credential.resolve(&route).await {
                Ok(_) => Ok((Some(revision), None)),
                Err(
                    crate::auth::OAuthError::ReauthenticationRequired
                    | crate::auth::OAuthError::AuthorizationDenied,
                ) => Err("authorizationRequired"),
                Err(_) => Err("authorizationUnavailable"),
            },
            Ok(SendAdmission::Blocked(reason)) => Err(reason),
            Ok(SendAdmission::Paused) => {
                drop(service);
                wake.notified().await;
                continue;
            }
            Err(error) if error.code == ErrorCode::NotFound => return,
            Err(_) => Err("authorizationUnavailable"),
        };
        let (admission_revision, independent_item) = match blocked {
            Ok(admission) => admission,
            Err(reason) => {
                let id = account_id.clone();
                let now = clock.now();
                if let Ok(changed) = blocking(&service, move |service| {
                    service.record_oauth_send_blocked(&id, reason, now)
                })
                .await
                {
                    let newly_blocked = !changed.is_empty();
                    shared.announce(changed);
                    if newly_blocked {
                        // Check for password-routed alias jobs behind the
                        // newly blocked items before waiting for a wakeup.
                        continue;
                    }
                }
                drop(service);
                tokio::select! { () = tokio::time::sleep(Duration::from_secs(60)) => {}, () = wake.notified() => {} }
                continue;
            }
        };
        let id = account_id.clone();
        let now = clock.now();
        let claiming = shared.clone();
        let step = blocking(&service, move |service| {
            claiming.claim(|| {
                if admission_revision
                    .is_some_and(|revision| service.revision(&id).ok() != Some(revision))
                {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                let mut resumed = if admission_revision.is_some() || independent_item.is_some() {
                    service.clear_oauth_send_blocked(&id, now, independent_item.as_deref())?
                } else {
                    Vec::new()
                };
                let mut step = service.outbox_step(&id, now, independent_item.as_deref())?;
                resumed.append(&mut step.changed);
                step.changed = resumed;
                let sending = matches!(&step.next, Next::Job { .. });
                Ok((step, sending))
            })
        })
        .await;
        let (step, _active) = match step {
            Ok(Some(step)) => step,
            Ok(None) => {
                drop(service);
                wake.notified().await;
                continue;
            }
            Err(_) => {
                // The store was busy or unavailable; try again shortly.
                drop(service);
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(5)) => {}
                    () = wake.notified() => {}
                }
                continue;
            }
        };
        shared.announce(step.changed);
        match step.next {
            Next::Gone => return,
            Next::Wait(at) => {
                drop(service);
                let wait = at
                    .map(|at| (at - clock.now()).to_std().unwrap_or(Duration::ZERO))
                    .unwrap_or(clock.poll_cap())
                    .min(clock.poll_cap());
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = wake.notified() => {}
                }
            }
            Next::Job { job } => {
                let item_id = job.item.id.clone();
                if job.item.attempts == 1 {
                    let is_non_ui = shared
                        .non_ui_outbox_ids
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .remove(&item_id);
                    if !is_non_ui
                        && let Some(draft_id) = job.item.draft_id.clone()
                        && shared.on_committed.get().is_some()
                    {
                        let shared_commit = shared.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            if let Some(hook) = shared_commit.on_committed.get() {
                                hook(&draft_id);
                            }
                        })
                        .await;
                    }
                }
                let outcome = send_claimed(&shared, &service, &job, clock.now()).await;
                let first_queued = job.retry_started_at;
                record(
                    &shared,
                    &service,
                    &item_id,
                    job.item.attempts,
                    first_queued,
                    outcome,
                )
                .await;
                copy_wake.notify_one();
            }
        }
    }
}

/// Protocol adapters preserve the existing queue's accepted/failed/unknown
/// boundary without inventing an SMTP status for an EWS response.
enum SubmitOutcome {
    Smtp(SmtpOutcome),
    Accepted,
    Failed(OutboxError),
    Unknown,
}

async fn send_claimed(
    shared: &Arc<Shared>,
    service: &Arc<Mutex<AccountService>>,
    job: &ClaimedJob,
    now: DateTime<Utc>,
) -> Result<SubmitOutcome, OutboxError> {
    let mut mime = read_snapshot(job)
        .await
        .ok_or_else(|| OutboxError::reason("snapshotMissing"))?;
    if job.item.attempts == 1
        && let Some(scheduled) = job
            .item
            .scheduled_at
            .as_deref()
            .and_then(crate::send::clock::parse_stamp)
        && now - scheduled > chrono::Duration::minutes(5)
    {
        let rewritten =
            crate::smtp::message::replace_date_header(&mime, crate::smtp::message::local_at(now));
        let blobs = job.blobs.clone();
        if let Ok(Ok((stored, rewritten_bytes))) =
            tokio::task::spawn_blocking(move || blobs.put(&rewritten).map(|b| (b, rewritten))).await
        {
            let refresh_id = job.item.id.clone();
            if blocking(service, move |service| {
                service.refresh_sending_snapshot(&refresh_id, &stored, now)
            })
            .await
            .is_ok()
            {
                mime = rewritten_bytes;
            }
        }
    }
    let id = job.item.account_id.clone();
    let from = job.envelope.from.clone();
    let item_id = job.item.id.clone();
    // Resolve ownership and its current endpoint together. An alias edit can
    // commit while the frozen message is being read.
    let plan = match blocking(service, move |service| {
        Ok(service.submit_plan(&id, &from, &item_id))
    })
    .await
    .map_err(PlanError::from)
    .and_then(std::convert::identity)
    {
        Ok(plan) => plan,
        Err(PlanError::Account(error)) if error.field.as_deref() == Some("sentFolder") => {
            return Err(OutboxError::reason("sentFolderUnavailable"));
        }
        Err(PlanError::Account(error))
            if matches!(
                error.code,
                ErrorCode::SenderUnavailable | ErrorCode::NotFound
            ) =>
        {
            return Err(OutboxError::reason("accountChanged"));
        }
        Err(error) => return Ok(SubmitOutcome::Smtp(plan_failure(&error))),
    };
    let hook = data_started(shared, service, job.item.id.clone());
    match plan {
        SubmitPlan::Ews { plan, saved_folder } => {
            Ok(send_via_ews(&plan, &mime, &job.envelope, saved_folder.as_deref(), hook).await)
        }
        SubmitPlan::Graph { plan } => Ok(send_via_graph(&plan, &mime, &job.envelope, hook).await),
        SubmitPlan::Smtp {
            plan,
            account_server,
        } => {
            let attempt = smtp::send_with_tls(
                &plan.route,
                &plan.login,
                &job.envelope,
                &mime,
                &shared.config.timeouts,
                &shared.config.tls,
                hook,
            )
            .await;
            if account_server {
                let account_id = job.item.account_id.clone();
                let size = attempt.advertised_size;
                blocking(service, move |service| {
                    service.record_smtp_size(&account_id, size);
                    Ok(())
                })
                .await
                .ok();
            }
            Ok(SubmitOutcome::Smtp(attempt.outcome))
        }
    }
}

async fn send_via_ews(
    plan: &EwsPlan,
    mime: &[u8],
    envelope: &crate::smtp::message::SmtpEnvelope,
    saved_folder: Option<&str>,
    hook: DataStarted,
) -> SubmitOutcome {
    use crate::smtp::{FailureReason, PreDataFailure};
    let mut client =
        match EwsClient::connect(&plan.route, &plan.endpoint, &plan.user, &plan.password).await {
            Ok(client) => client,
            Err(error) => {
                let (reason, retry) = match error {
                    EwsError::Net(crate::net::NetError::Certificate(_)) => {
                        (FailureReason::Certificate, false)
                    }
                    EwsError::Net(crate::net::NetError::Proxy(_)) => (FailureReason::Proxy, true),
                    EwsError::Net(crate::net::NetError::Tls(_)) => {
                        (FailureReason::TlsVerification, false)
                    }
                    EwsError::Timeout | EwsError::Net(crate::net::NetError::Timeout) => {
                        (FailureReason::Timeout, true)
                    }
                    EwsError::Net(_) => (FailureReason::Network, true),
                    EwsError::Authentication => (FailureReason::AuthRejected, false),
                    EwsError::AuthUnsupported => (FailureReason::AuthUnavailable, false),
                    _ => (FailureReason::Protocol, false),
                };
                let failure = PreDataFailure::new(reason);
                return SubmitOutcome::Smtp(if retry {
                    SmtpOutcome::Transient(failure)
                } else {
                    SmtpOutcome::Permanent(failure)
                });
            }
        };
    match client.send(mime, envelope, saved_folder, hook).await {
        Ok(()) => SubmitOutcome::Accepted,
        Err(EwsError::DataMarkFailed) => {
            SubmitOutcome::Failed(OutboxError::reason("dataMarkFailed"))
        }
        Err(EwsError::Server { .. } | EwsError::Authentication | EwsError::NotFound) => {
            SubmitOutcome::Failed(OutboxError::reason("rejectedAfterData"))
        }
        Err(EwsError::Unknown) => SubmitOutcome::Unknown,
        // The EWS transport returns these only before the durable callback.
        // Errors after it may have sent bytes and are explicitly `Unknown`.
        Err(EwsError::Timeout | EwsError::Net(crate::net::NetError::Timeout)) => {
            SubmitOutcome::Smtp(SmtpOutcome::Transient(PreDataFailure::new(
                FailureReason::Timeout,
            )))
        }
        Err(EwsError::Net(crate::net::NetError::Tls(_))) => {
            SubmitOutcome::Failed(OutboxError::reason("tlsVerification"))
        }
        Err(EwsError::Net(crate::net::NetError::Certificate(_))) => {
            SubmitOutcome::Failed(OutboxError::reason("certificate"))
        }
        Err(EwsError::Net(crate::net::NetError::Proxy(_))) => SubmitOutcome::Smtp(
            SmtpOutcome::Transient(PreDataFailure::new(FailureReason::Proxy)),
        ),
        Err(EwsError::Net(_)) => SubmitOutcome::Smtp(SmtpOutcome::Transient(PreDataFailure::new(
            FailureReason::Network,
        ))),
        Err(EwsError::TooLarge) => SubmitOutcome::Failed(OutboxError::reason("messageTooLarge")),
        Err(EwsError::AuthUnsupported) => {
            SubmitOutcome::Failed(OutboxError::reason("authUnavailable"))
        }
        Err(EwsError::Protocol) => SubmitOutcome::Failed(OutboxError::reason("protocol")),
    }
}

async fn send_via_graph(
    plan: &crate::accounts::sync_plan::GraphPlan,
    mime: &[u8],
    envelope: &crate::smtp::message::SmtpEnvelope,
    hook: DataStarted,
) -> SubmitOutcome {
    use crate::graph::GraphError;
    use crate::smtp::{FailureReason, PreDataFailure};
    match crate::graph::send_mail(plan, envelope, mime, hook.run()).await {
        Ok(()) => SubmitOutcome::Accepted,
        Err(GraphError::DataMarkFailed) => {
            SubmitOutcome::Failed(OutboxError::reason("dataMarkFailed"))
        }
        Err(GraphError::Unknown) => SubmitOutcome::Unknown,
        Err(GraphError::SignInRequired | GraphError::Authentication) => SubmitOutcome::Smtp(
            SmtpOutcome::Permanent(PreDataFailure::new(FailureReason::SignInRequired)),
        ),
        Err(GraphError::Forbidden) => SubmitOutcome::Smtp(SmtpOutcome::Permanent(
            PreDataFailure::new(FailureReason::ProviderPolicy),
        )),
        Err(GraphError::TooLarge) => SubmitOutcome::Failed(OutboxError::reason("messageTooLarge")),
        Err(GraphError::InvalidRecipient) => {
            SubmitOutcome::Failed(OutboxError::reason("recipientRejected"))
        }
        Err(
            GraphError::BadRequest
            | GraphError::NotFound
            | GraphError::FolderAlreadyExists
            | GraphError::FolderRejected,
        ) => SubmitOutcome::Failed(OutboxError::reason("rejectedAfterData")),
        Err(GraphError::Proxy) => SubmitOutcome::Smtp(SmtpOutcome::Transient(PreDataFailure::new(
            FailureReason::Proxy,
        ))),
        Err(GraphError::Timeout) => SubmitOutcome::Smtp(SmtpOutcome::Transient(
            PreDataFailure::new(FailureReason::Timeout),
        )),
        Err(GraphError::RateLimited | GraphError::Server(_) | GraphError::Network) => {
            SubmitOutcome::Smtp(SmtpOutcome::Transient(PreDataFailure::new(
                FailureReason::Network,
            )))
        }
        Err(GraphError::SyncStateInvalid | GraphError::Protocol) => {
            SubmitOutcome::Failed(OutboxError::reason("protocol"))
        }
    }
}

/// Persists "the body is about to be written" before the first body byte.
fn data_started(
    shared: &Arc<Shared>,
    service: &Arc<Mutex<AccountService>>,
    id: String,
) -> DataStarted {
    let service = service.clone();
    let clock = shared.config.clock.clone();
    DataStarted::new(move || async move {
        let now = clock.now();
        blocking(&service, move |service| {
            service.outbox_data_started(&id, now)
        })
        .await
        .map_err(|_| ())
    })
}

async fn record(
    shared: &Arc<Shared>,
    service: &Arc<Mutex<AccountService>>,
    id: &str,
    attempts: u32,
    first_queued: DateTime<Utc>,
    outcome: Result<SubmitOutcome, OutboxError>,
) {
    let now = shared.config.clock.now();
    let id = id.to_owned();
    let transition = match outcome {
        Ok(SubmitOutcome::Smtp(outcome)) => {
            schedule::transition(outcome, attempts, first_queued, now)
        }
        Ok(SubmitOutcome::Accepted) => Transition::Accept(super::types::ServerReplyInfo {
            code: None,
            text: "EWS accepted".into(),
        }),
        Ok(SubmitOutcome::Failed(error)) => Transition::Fail(error),
        Ok(SubmitOutcome::Unknown) => Transition::Unknown(OutboxError::reason("unknown")),
        Err(error) => Transition::Fail(error),
    };
    let result = blocking(service, move |service| match transition {
        Transition::Requeue { at, error } => service.outbox_requeue(&id, at, &error, now),
        Transition::Fail(error) => service.outbox_fail(&id, &error, now),
        Transition::Unknown(error) => service.outbox_unknown(&id, &error, now),
        Transition::Accept(reply) => service.outbox_accept(&id, &reply, now),
    })
    .await;
    // If this write fails the item stays `sending`; startup recovery settles
    // it (queued or unknown by the body-start mark), never a silent resend.
    if let Ok(Some(changed)) = result {
        let accepted = (changed.item.state == OutboxState::Accepted
            && changed.item.resolution.is_none())
        .then(|| changed.item.account_id.clone());
        shared.announce(vec![changed]);
        if let (Some(account_id), Some(hook)) = (accepted, shared.on_accepted.get()) {
            hook(&account_id);
        }
    }
}

/// Reads the item's snapshot from the blob store, hash and size verified.
async fn read_snapshot(job: &ClaimedJob) -> Option<Vec<u8>> {
    let snapshot = job.snapshot.clone()?;
    let blobs = job.blobs.clone();
    tokio::task::spawn_blocking(move || blobs.read(&snapshot).ok())
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
mod removal_tests {
    use super::*;
    use crate::secrets::test_support::MemorySecrets;

    #[tokio::test]
    async fn shutdown_leaves_new_work_queued_and_waits_for_the_existing_claim() {
        let directory = tempfile::TempDir::new().unwrap();
        let service = Arc::new(Mutex::new(
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap(),
        ));
        let manager = OutboxManager::new(
            &service,
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
            SendConfig::default(),
        );
        let (_, active) = manager.shared.claim(|| Ok(((), true))).unwrap().unwrap();
        manager.begin_shutdown();
        assert!(
            !manager.shutdown_idle(),
            "a claimed transaction still owns its result commit"
        );
        assert!(
            manager
                .shared
                .claim(|| -> Result<((), bool), AppError> {
                    panic!("paused queue must not be inspected or claimed")
                })
                .unwrap()
                .is_none()
        );
        drop(active);
        assert!(manager.shutdown_idle());
        manager.cancel_shutdown();
        assert!(manager.shared.claim(|| Ok(((), false))).unwrap().is_some());
    }

    #[tokio::test]
    async fn a_shutdown_racing_a_claim_cannot_report_idle_before_the_claim_finishes() {
        let directory = tempfile::TempDir::new().unwrap();
        let service = Arc::new(Mutex::new(
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap(),
        ));
        let manager = Arc::new(OutboxManager::new(
            &service,
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
            SendConfig::default(),
        ));
        let (_, existing) = manager.shared.claim(|| Ok(((), true))).unwrap().unwrap();
        let existing = existing.expect("first account has an active delivery");
        let (entered, entered_rx) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        let shared = manager.shared.clone();
        let claimant = std::thread::spawn(move || {
            shared
                .claim(|| {
                    entered.send(()).unwrap();
                    release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                    Ok(((), true))
                })
                .unwrap()
                .unwrap()
                .1
        });
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        // A second account is still in its transaction when the first account
        // finishes sending. Its guard must be releasable on the async worker.
        let (stopped, stopped_rx) = std::sync::mpsc::channel();
        let (finished, finished_rx) = std::sync::mpsc::channel();
        let stopping = manager.clone();
        let stopper = std::thread::spawn(move || {
            stopping.begin_shutdown();
            stopped
                .send((stopping.shared.paused(), stopping.shutdown_idle()))
                .unwrap();
            drop(existing);
            finished.send(stopping.shutdown_idle()).unwrap();
            assert!(
                stopping
                    .shared
                    .claim(|| -> Result<((), bool), AppError> {
                        panic!("a delayed claim entered storage after shutdown")
                    })
                    .unwrap()
                    .is_none()
            );
        });
        let observed = stopped_rx.recv_timeout(Duration::from_secs(2));
        let idle_after_drop = finished_rx.recv_timeout(Duration::from_secs(2));
        release.send(()).unwrap();
        let active = claimant.join().unwrap();
        stopper.join().unwrap();
        assert_eq!(
            observed.expect("shutdown waited for the claim lock"),
            (true, false)
        );
        assert!(!idle_after_drop.expect("releasing an active send waited for another claim"));
        assert!(!manager.shutdown_idle());
        drop(active);
        assert!(manager.shutdown_idle());
        manager.cancel_shutdown();
        assert!(manager.shared.claim(|| Ok(((), true))).unwrap().is_some());
    }

    #[tokio::test]
    async fn retired_outbox_rejects_delayed_start_and_wake() {
        let directory = tempfile::TempDir::new().unwrap();
        let service = Arc::new(Mutex::new(
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap(),
        ));
        let manager = OutboxManager::new(
            &service,
            Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
            SendConfig::default(),
        );
        let id = uuid::Uuid::new_v4().to_string();
        manager.start(&id);
        assert_eq!(manager.workers.lock().unwrap().len(), 1);
        manager.retire(&id);
        manager.start(&id);
        manager.wake(&id);
        assert!(manager.workers.lock().unwrap().is_empty());
    }
}
