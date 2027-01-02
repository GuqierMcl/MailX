//! Each target has one bounded FIFO and one worker. The shared fair semaphore
//! is held only during final authorization and transport, never during backoff.
use super::{
    Notifications,
    channels::{Outcome, PreparedRequest, RateLimit, ResponseContext},
    display::{Display, LIFETIME},
    limits::Limits,
    policy::{Arrival, Batch},
    push_wire::{PushNotice, Signatures},
    verification::{Preview, Verifier},
};
use crate::auth::{
    ValidatedSession,
    notifications::{MAX_TARGETS, Source},
    web_push::VerificationMode,
};
use futures_util::future::BoxFuture;
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{RwLock, Semaphore, mpsc, oneshot},
    task::JoinSet,
    time::{Instant, sleep_until},
};
use uuid::Uuid;

const RECOGNITION_BUDGET: Duration = Duration::from_secs(2);
const QUEUE: usize = 16;
const RECENT_IDS: usize = 4096;
const MAX_IN_FLIGHT: usize = 4;
const TEST_INTERVAL: Duration = Duration::from_secs(5);

type Response = BoxFuture<'static, Outcome>;
pub(super) type Transport = Arc<dyn Fn(PreparedRequest, ResponseContext) -> Response + Send + Sync>;
/// Binds a transport to the network route in force for one attempt.
pub(super) type Network = Arc<dyn Fn() -> Result<Transport, Outcome> + Send + Sync>;

#[derive(Clone)]
pub(super) struct Target {
    pub id: String,
    pub revision: u32,
    pub browser: Option<Arc<Display>>,
}

impl Target {
    pub fn external(id: String, revision: u32) -> Self {
        Self {
            id,
            revision,
            browser: None,
        }
    }
    pub fn push(display: Arc<Display>) -> Self {
        Self {
            id: display.grant_id.clone(),
            revision: display.revision,
            browser: Some(display),
        }
    }

    fn recipient_limit(&self) -> RateLimit {
        let kind = if self.browser.is_some() {
            "push"
        } else {
            "external"
        };
        RateLimit::shared(&[kind, &self.id, &self.revision.to_string()], 0, 0)
    }

    fn current(&self, service: &Notifications) -> bool {
        if let Some(display) = &self.browser {
            return service
                .auth
                .push_grants()
                .is_some_and(|g| display.current(&g));
        }
        service.auth.notification_grants().is_some_and(|grants| {
            grants
                .iter()
                .any(|g| g.id == self.id && g.revision == self.revision)
        })
    }
}

pub(super) struct Sample {
    pub session: ValidatedSession,
    pub reply: oneshot::Sender<&'static str>,
}

pub(super) enum Dispatch {
    Incoming(Arrival, Vec<Target>),
    Sample(Target, Box<Sample>),
}

struct Lane {
    tx: mpsc::Sender<Job>,
    // Revisions start at 1. A test must not time out behind a known platform wait.
    waiting: Arc<AtomicU32>,
}

struct Job {
    target: Target,
    work: Work,
}

enum Work {
    Automatic(Arc<Batch>, Option<Vec<String>>),
    Sample(Box<Sample>),
}

type Recheck = Box<dyn Fn(&Source, &mut Vec<String>) -> bool + Send + Sync>;

struct Dispatcher {
    service: Arc<Notifications>,
    recheck: Recheck,
    slots: Semaphore,
    limits: Mutex<Limits>,
    signatures: Signatures,
    network: Network,
    verifier: Arc<dyn Verifier>,
    readers: Semaphore,
    blocking: Arc<RwLock<()>>,
}

pub(super) async fn run(
    service: Arc<Notifications>,
    recheck: Recheck,
    mut input: mpsc::Receiver<Dispatch>,
    network: Network,
    verifier: Arc<dyn Verifier>,
) {
    let dispatcher = Arc::new(Dispatcher {
        service,
        recheck,
        slots: Semaphore::new(MAX_IN_FLIGHT),
        limits: Mutex::default(),
        signatures: Signatures::default(),
        network,
        verifier,
        readers: Semaphore::new(4),
        blocking: Arc::default(),
    });
    let mut workers = JoinSet::new();
    let mut queues: HashMap<String, Lane> = HashMap::new();
    let mut sessions = dispatcher.service.auth.subscribe_session_changes();
    loop {
        let event = tokio::select! {
            biased;
            _ = dispatcher.service.shutdown.notified() => break,
            changed = sessions.changed() => {
                if changed.is_err() { break; }
                let auth = dispatcher.service.auth.clone();
                let _ = tokio::task::spawn_blocking(move || auth.refresh_push_grants()).await;
                continue;
            }
            event = input.recv() => match event { Some(event) => event, None => break },
        };
        while workers.try_join_next().is_some() {}
        queues.retain(|_, lane| !lane.tx.is_closed());
        // Finish all per-browser reservations before any worker chooses the
        // newest five eligible candidates from the union of this batch.
        let mut pending = Vec::new();
        let mut enqueue = |mut job: Job| {
            let id = &job.target.id;
            if !queues.contains_key(id) && queues.len() < MAX_TARGETS * 4 {
                let (tx, rx) = mpsc::channel(QUEUE);
                let waiting = Arc::new(AtomicU32::new(0));
                workers.spawn(dispatcher.clone().deliver(rx, waiting.clone()));
                queues.insert(id.clone(), Lane { tx, waiting });
            }
            if let Some(lane) = queues.get(id)
                && !(matches!(job.work, Work::Sample(_))
                    && lane.waiting.load(Ordering::Acquire) == job.target.revision)
                && let Ok(slot) = lane.tx.clone().try_reserve_owned()
            {
                if let Some(display) = &job.target.browser
                    && let Work::Automatic(batch, reserved) = &mut job.work
                {
                    let mut ids = batch.ids.clone();
                    if !display.live()
                        || !dispatcher.service.registry.lock().is_ok_and(|mut r| {
                            r.reserve(
                                display,
                                &batch.arrival.source,
                                &mut ids,
                                Some(batch.event_id),
                            )
                        })
                    {
                        dispatcher.service.release_display(&job.target);
                        return;
                    }
                    *reserved = Some(ids);
                }
                pending.push((slot, job));
            } else {
                dispatcher.service.release_display(&job.target);
                dispatcher.service.report(&job.target, None);
                if let Work::Sample(sample) = job.work {
                    let _ = sample.reply.send("rateLimited");
                }
            }
        };
        match event {
            Dispatch::Sample(target, sample) => enqueue(Job {
                target,
                work: Work::Sample(sample),
            }),
            Dispatch::Incoming(arrival, targets) => {
                if let Some(batch) = arrival.filter().map(Arc::new) {
                    for target in targets {
                        enqueue(Job {
                            target,
                            work: Work::Automatic(batch.clone(), None),
                        });
                    }
                } else {
                    for target in targets {
                        dispatcher.service.release_display(&target);
                    }
                }
            }
        }
        for (slot, job) in pending {
            slot.send(job);
        }
    }
    workers.shutdown().await;
    // Aborting a lane cannot stop a blocking operation already in progress.
    // After joining the lanes no new checks or suspension writes can start.
    drop(dispatcher.blocking.write().await);
}

// A lane holds all versions of one target. Only the current job can be in
// flight. Retain terminal IDs separately so overlapping batches stay distinct.
#[derive(Default)]
struct Recent {
    entries: VecDeque<(Instant, Source, Vec<String>)>,
    count: usize,
}

impl Recent {
    fn select(&mut self, batch: &Batch, now: Instant) -> Option<Vec<String>> {
        while self
            .entries
            .front()
            .is_some_and(|(expires, _, _)| *expires <= now)
        {
            if let Some((_, _, ids)) = self.entries.pop_front() {
                self.count -= ids.len();
            }
        }
        let source = &batch.arrival.source;
        let ids: Vec<_> = batch
            .ids
            .iter()
            .filter(|id| {
                !self
                    .entries
                    .iter()
                    .any(|(_, key, seen)| key == source && seen.contains(id))
            })
            .cloned()
            .collect();
        if self.count + ids.len() > RECENT_IDS {
            return None;
        }
        Some(ids)
    }

    fn remember(&mut self, source: Source, ids: Vec<String>) {
        self.count += ids.len();
        self.entries
            .push_back((Instant::now() + LIFETIME, source, ids));
    }
}

#[derive(Clone)]
struct Delivery {
    target: Target,
    batch: Option<Arc<Batch>>,
    test: Option<ValidatedSession>,
    ids: Vec<String>,
    frozen: Option<Vec<String>>,
    verification: VerificationMode,
    delivery_id: Uuid,
    deadline: Instant,
}

enum Attempt {
    Send(Vec<String>, VerificationMode, Vec<RateLimit>, Response),
    Wait(Instant),
    /// The network route cannot be used. Nothing was sent.
    Unroutable(Outcome),
    Cancel,
}

impl Dispatcher {
    async fn run_blocking<T: Send + 'static>(
        &self,
        op: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, tokio::task::JoinError> {
        // Keep the guard inside the closure even when the caller times out.
        let guard = self.blocking.clone().read_owned().await;
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            op()
        })
        .await
    }

    async fn recognize(&self, source: &Source, email: &str) -> Option<Uuid> {
        let code = self.verifier.recognize(email.to_owned()).await?;
        let verifier = self.verifier.clone();
        let source = source.clone();
        let email = email.to_owned();
        self.run_blocking(move || {
            let (id, current) = verifier.cached(&source, &email)?;
            (code == current).then_some(id)
        })
        .await
        .ok()?
    }

    async fn recognize_batch(self: &Arc<Self>, batch: &Arc<Batch>) -> HashMap<String, Uuid> {
        let until = Instant::now() + RECOGNITION_BUDGET;
        let mut hits = HashMap::new();
        let mut attempted = 0;
        let Ok(_slot) = self.readers.try_acquire() else {
            return hits;
        };
        let mut candidates: Vec<_> = batch
            .ids
            .iter()
            .filter_map(|id| batch.arrival.candidates.get(id).map(|end| (id, *end)))
            .collect();
        // Every candidate has the same lifetime. POP3 enumeration need not be chronological.
        candidates.sort_by_key(|(_, end)| std::cmp::Reverse(*end));
        for (id, _) in candidates {
            if attempted == 5 || Instant::now() >= until {
                break;
            }
            let mut changes = self.service.auth.notification_changes.subscribe();
            let Some(mut allowed_until) = self.read_deadline(batch, id, until).await else {
                continue;
            };
            if Instant::now() >= allowed_until || self.service.stopped.load(Ordering::Acquire) {
                break;
            }
            attempted += 1;
            let read = self.recognize(&batch.arrival.source, id);
            tokio::pin!(read);
            loop {
                tokio::select! {
                    biased;
                    _ = sleep_until(allowed_until) => {},
                    _ = changes.changed() => {},
                    hit = &mut read => {
                        if let Some(recognition) = hit && Instant::now() < until {
                            hits.insert(id.clone(), recognition);
                        }
                        break;
                    }
                }
                let Some(next) = self.read_deadline(batch, id, until).await else {
                    break;
                };
                allowed_until = next;
            }
        }
        hits
    }

    async fn read_deadline(
        self: &Arc<Self>,
        batch: &Arc<Batch>,
        id: &str,
        until: Instant,
    ) -> Option<Instant> {
        if Instant::now() >= until {
            return None;
        }
        let reader = self.clone();
        let mail = batch.clone();
        let email = id.to_owned();
        let check = self.run_blocking(move || {
            let displays = reader
                .service
                .registry
                .lock()
                .ok()?
                .readers(mail.event_id, &email);
            displays
                .iter()
                .find(|d| d.live() && reader.can_read(d, &mail, email.clone()))
                .map(|d| d.deadline.min(until))
        });
        tokio::time::timeout_at(until, check).await.ok()?.ok()?
    }

    fn can_read(&self, display: &Display, batch: &Batch, email: String) -> bool {
        let mut ids = vec![email];
        let source = &batch.arrival.source;
        if !(self.recheck)(source, &mut ids) {
            return false;
        }
        self.service
            .auth
            .with_push_delivery(
                &display.grant_id,
                display.revision,
                None,
                Some(source),
                |config| {
                    display.live()
                        && display.authorized(&config.grant, source)
                        && self.service.retain_eligible(&batch.arrival, &mut ids)
                        && self.service.preview_allowed(&batch.arrival)
                },
            )
            .unwrap_or(false)
    }

    fn authorize_push(
        &self,
        display: &Display,
        delivery: &Delivery,
        mut ids: Vec<String>,
        transport: Result<Transport, Outcome>,
    ) -> Attempt {
        let source = delivery.batch.as_ref().map(|batch| &batch.arrival.source);
        let previews = delivery
            .batch
            .as_ref()
            .map(|batch| batch.previews(display, &ids, self.verifier.as_ref()))
            .unwrap_or_default();
        self.service
            .auth
            .with_push_delivery(
                &display.grant_id,
                display.revision,
                delivery.test.as_ref(),
                source,
                |config| {
                    if !display.live()
                        || Instant::now() >= delivery.deadline
                        || self.service.stopped.load(Ordering::Acquire)
                    {
                        return Attempt::Cancel;
                    }
                    let display_id = display.id;
                    let (verification, notice) = if let Some(batch) = &delivery.batch {
                        if !display.authorized(&config.grant, &batch.arrival.source)
                            || !self.service.retain_eligible(&batch.arrival, &mut ids)
                            || delivery
                                .frozen
                                .as_ref()
                                .is_some_and(|frozen| *frozen != ids)
                        {
                            return Attempt::Cancel;
                        }
                        let preview = if self.service.preview_allowed(&batch.arrival) {
                            ids.iter().find_map(|id| previews.get(id.as_str()))
                        } else {
                            None
                        };
                        match preview {
                            Some(Preview::Code(code)) => (
                                VerificationMode::Code,
                                PushNotice::Code {
                                    display_id,
                                    code,
                                    expires_at: display.expires_ms,
                                },
                            ),
                            Some(Preview::Hint) => (
                                VerificationMode::Hint,
                                PushNotice::Mail {
                                    display_id,
                                    count: ids.len(),
                                    hint: true,
                                },
                            ),
                            None => (
                                VerificationMode::Off,
                                PushNotice::Mail {
                                    display_id,
                                    count: ids.len(),
                                    hint: false,
                                },
                            ),
                        }
                    } else {
                        (VerificationMode::Off, PushNotice::Test { display_id })
                    };
                    if delivery.frozen.is_some() && verification != delivery.verification {
                        return Attempt::Cancel;
                    }
                    let ttl = display.ttl(config.grant.expires_at);
                    if ttl == 0 {
                        return Attempt::Cancel;
                    }
                    let Ok(request) = config.subscription.prepare(
                        &self.signatures,
                        &config.key,
                        config.contact.as_deref(),
                        &notice,
                        ttl,
                    ) else {
                        return Attempt::Cancel;
                    };
                    let transport = match transport {
                        Ok(transport) => transport,
                        Err(outcome) => return Attempt::Unroutable(outcome),
                    };
                    let limits = vec![delivery.target.recipient_limit()];
                    if let Err(ready) = self
                        .limits
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .reserve(&limits, Instant::now())
                    {
                        return Attempt::Wait(ready);
                    }
                    if let Some(batch) = &delivery.batch
                        && let Ok(mut registry) = self.service.registry.lock()
                    {
                        registry.sent(display, batch, &ids, verification);
                    }
                    Attempt::Send(
                        ids,
                        verification,
                        limits,
                        transport(request, ResponseContext::WebPush),
                    )
                },
            )
            .unwrap_or(Attempt::Cancel)
    }

    async fn deliver(self: Arc<Self>, mut queue: mpsc::Receiver<Job>, waiting: Arc<AtomicU32>) {
        let mut recent = Recent::default();
        let mut next_sample = Instant::now();
        while let Ok(Some(job)) = tokio::time::timeout(LIFETIME, queue.recv()).await {
            let now = Instant::now();
            let (batch, test, ids, deadline) = match &job.work {
                Work::Automatic(batch, reserved) => {
                    let deadline = batch.arrival.received + LIFETIME;
                    let ids = reserved.clone().or_else(|| recent.select(batch, now));
                    let Some(ids) = ids.filter(|_| now < deadline) else {
                        self.service.release_display(&job.target);
                        self.service.report(&job.target, None);
                        continue;
                    };
                    if ids.is_empty() {
                        self.service.release_display(&job.target);
                        continue;
                    }
                    (Some(batch.clone()), None, ids, deadline)
                }
                Work::Sample(sample) => {
                    if sample.reply.is_closed() {
                        continue;
                    }
                    if now < next_sample {
                        if let Work::Sample(sample) = job.work {
                            let _ = sample.reply.send("rateLimited");
                        }
                        continue;
                    }
                    next_sample = now + TEST_INTERVAL;
                    (
                        None,
                        Some(sample.session.clone()),
                        Vec::new(),
                        now + Duration::from_secs(20),
                    )
                }
            };
            let mut deadline = deadline;
            if let Some(display) = &job.target.browser {
                deadline = deadline.min(display.deadline);
                if let Some(batch) = &batch {
                    if display.focus_until > Instant::now() {
                        sleep_until(display.focus_until).await;
                    }
                    if !display.live() {
                        self.service.release_display(&job.target);
                        continue;
                    }
                    if display.mode != VerificationMode::Off && !batch.arrival.candidates.is_empty()
                    {
                        batch
                            .recognized
                            .get_or_init(|| self.recognize_batch(batch))
                            .await;
                    }
                }
            }
            let mut delivery = Delivery {
                target: job.target,
                batch,
                test,
                ids,
                frozen: None,
                verification: VerificationMode::Off,
                delivery_id: Uuid::new_v4(),
                deadline,
            };
            let outcome = self.execute(&mut delivery, &waiting).await;
            if !matches!(outcome, Outcome::Accepted | Outcome::Unknown) {
                self.service.release_display(&delivery.target);
            } else if delivery.verification == VerificationMode::Code
                && let Some(display) = &delivery.target.browser
            {
                self.service.enable_copy(display);
            }
            let result = outcome.label();
            self.service.report(&delivery.target, Some(result));
            if let Work::Sample(sample) = job.work {
                let _ = sample.reply.send(result);
            }
            if delivery.target.browser.is_none()
                && let Some(batch) = delivery.batch
            {
                recent.remember(batch.arrival.source.clone(), delivery.ids);
            }
        }
    }

    async fn execute(self: &Arc<Self>, delivery: &mut Delivery, waiting: &AtomicU32) -> Outcome {
        let mut attempt = 0;
        let mut platform_wait = false;
        let mut ready = Instant::now();
        let mut changes = self.service.auth.notification_changes.subscribe();
        loop {
            if ready >= delivery.deadline || self.service.stopped.load(Ordering::Acquire) {
                return Outcome::Cancelled;
            }
            if delivery.batch.is_some() && !delivery.target.current(&self.service) {
                return Outcome::Cancelled;
            }
            if ready > Instant::now() {
                if platform_wait {
                    waiting.store(delivery.target.revision, Ordering::Release);
                }
                let changed = tokio::select! {
                    _ = changes.changed() => true,
                    _ = sleep_until(ready) => false,
                };
                waiting.store(0, Ordering::Release);
                if changed {
                    continue;
                }
            }
            let Ok(permit) = self.slots.acquire().await else {
                return Outcome::Cancelled;
            };
            let this = self.clone();
            let current = delivery.clone();
            let authorized = self.run_blocking(move || this.authorize(current)).await;
            let outcome = match authorized {
                Ok(Attempt::Send(ids, verification, limits, response)) => {
                    delivery.verification = verification;
                    delivery.frozen = Some(ids);
                    let outcome = response.await;
                    if let Outcome::RateLimited(Some(seconds)) = outcome {
                        self.limits.lock().unwrap_or_else(|e| e.into_inner()).defer(
                            &limits,
                            Instant::now(),
                            seconds,
                        );
                    }
                    outcome
                }
                Ok(Attempt::Wait(at)) if delivery.test.is_none() => {
                    platform_wait = true;
                    ready = at;
                    continue;
                }
                Ok(Attempt::Wait(_)) => return Outcome::RateLimited(None),
                Ok(Attempt::Unroutable(outcome)) => outcome,
                _ => return Outcome::Cancelled,
            };
            drop(permit);
            if let Outcome::Suspend(reason) = outcome {
                self.suspend(&delivery.target, reason).await;
            }
            attempt += 1;
            let Some(delay) = retry_delay(outcome, attempt, delivery.test.is_some()) else {
                return outcome;
            };
            platform_wait = matches!(outcome, Outcome::RateLimited(Some(_)));
            ready = Instant::now() + delay;
            if ready >= delivery.deadline {
                return outcome;
            }
        }
    }

    async fn suspend(&self, target: &Target, reason: &'static str) {
        self.service
            .auth
            .reject_delivery(&target.id, target.revision, target.browser.is_some());
        // Retry local state only. Never repeat a rejected network request.
        for delay in [0, 1, 5] {
            if delay != 0 {
                tokio::time::sleep(Duration::from_secs(delay)).await;
            }
            let target = target.clone();
            let auth = self.service.auth.clone();
            let saved = self
                .run_blocking(move || {
                    if target.browser.is_some() {
                        auth.expire_web_push(&target.id, target.revision)
                    } else {
                        auth.suspend_notification_target(&target.id, target.revision, reason)
                    }
                })
                .await;
            if matches!(saved, Ok(Ok(()))) {
                return;
            }
        }
        eprintln!(
            "[mailx-server] failed to persist notification suspension after three attempts, rejected revision remains blocked in memory"
        );
    }

    fn authorize(&self, delivery: Delivery) -> Attempt {
        // May read the proxy credential, so finish before taking the auth store.
        let transport = (self.network)();
        let source = delivery.batch.as_ref().map(|batch| &batch.arrival.source);
        let mut ids = delivery.ids.clone();
        if let Some(source) = source {
            if !(self.recheck)(source, &mut ids) {
                return Attempt::Cancel;
            }
            if ids.is_empty() {
                return Attempt::Cancel;
            }
        }
        let target = &delivery.target;
        if let Some(display) = &target.browser {
            return self.authorize_push(display, &delivery, ids, transport);
        }
        self.service
            .auth
            .with_delivery(
                &target.id,
                target.revision,
                delivery.test.as_ref(),
                source,
                |config| {
                    if let Some(batch) = &delivery.batch {
                        if !self.service.retain_eligible(&batch.arrival, &mut ids)
                            || delivery
                                .frozen
                                .as_ref()
                                .is_some_and(|frozen| *frozen != ids)
                        {
                            return Attempt::Cancel;
                        }
                        debug_assert_ne!(batch.event_id, delivery.delivery_id);
                    }
                    let now = Instant::now();
                    if now >= delivery.deadline || self.service.stopped.load(Ordering::Acquire) {
                        return Attempt::Cancel;
                    }
                    let Ok(notice) = config.template.render(
                        &delivery.delivery_id.to_string(),
                        ids.len(),
                        delivery.test.is_some(),
                    ) else {
                        return Attempt::Cancel;
                    };
                    let Ok((request, context)) = config
                        .destination
                        .prepare(&notice, chrono::Utc::now().timestamp())
                    else {
                        return Attempt::Cancel;
                    };
                    let transport = match transport {
                        Ok(transport) => transport,
                        Err(outcome) => return Attempt::Unroutable(outcome),
                    };
                    let mut limits = config.destination.limits();
                    if limits.is_empty() {
                        limits.push(target.recipient_limit());
                    }
                    if let Err(ready) = self
                        .limits
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .reserve(&limits, now)
                    {
                        return Attempt::Wait(ready);
                    }
                    Attempt::Send(
                        ids,
                        VerificationMode::Off,
                        limits,
                        transport(request, context),
                    )
                },
            )
            .unwrap_or(Attempt::Cancel)
    }
}

fn retry_delay(outcome: Outcome, attempt: usize, test: bool) -> Option<Duration> {
    if test || attempt >= 3 {
        return None;
    }
    let wait = match outcome {
        Outcome::NotSent => 0,
        Outcome::RateLimited(seconds) => seconds.unwrap_or_default(),
        _ => return None,
    };
    let minimum = if attempt == 1 { 1 } else { 5 };
    Some(Duration::from_secs(wait.max(minimum)).min(LIFETIME))
}

impl Outcome {
    fn label(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::NotSent => "notSent",
            Self::RateLimited(_) => "rateLimited",
            Self::Rejected(reason) | Self::Suspend(reason) => reason,
            Self::Unknown => "unknown",
            Self::Cancelled => "cancelled",
        }
    }
}

#[test]
fn retry_only_definite_failures_within_three_attempts() {
    assert_eq!(
        retry_delay(Outcome::NotSent, 1, false),
        Some(Duration::from_secs(1))
    );
    assert_eq!(
        retry_delay(Outcome::NotSent, 2, false),
        Some(Duration::from_secs(5))
    );
    assert_eq!(
        retry_delay(Outcome::RateLimited(Some(8)), 1, false),
        Some(Duration::from_secs(8))
    );
    assert_eq!(
        retry_delay(Outcome::RateLimited(Some(u64::MAX)), 2, false),
        Some(LIFETIME)
    );
    assert_eq!(retry_delay(Outcome::RateLimited(None), 3, false), None);
    assert_eq!(retry_delay(Outcome::NotSent, 1, true), None);
    assert_eq!(retry_delay(Outcome::Unknown, 1, false), None);
}
