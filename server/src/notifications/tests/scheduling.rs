use super::*;
use channels::{Outcome, ResponseContext};
use tokio::time::{advance, timeout};

pub(super) struct Request {
    pub host: String,
    pub body: Value,
    pub context: ResponseContext,
    pub reply: oneshot::Sender<Outcome>,
}

pub(super) struct Receiver {
    attempts: mpsc::UnboundedReceiver<Request>,
    worker: tokio::task::JoinHandle<()>,
}

impl Receiver {
    pub fn start(service: &Arc<Notifications>) -> Self {
        let (tx, attempts) = mpsc::unbounded_channel();
        let transport: scheduler::Transport = Arc::new(move |request, context| {
            let tx = tx.clone();
            Box::pin(async move {
                let (reply, result) = oneshot::channel();
                tx.send(Request {
                    host: request.url.host_str().unwrap().to_owned(),
                    body: serde_json::from_slice(&request.body).unwrap(),
                    context,
                    reply,
                })
                .unwrap();
                result.await.unwrap()
            })
        });
        let worker = tokio::spawn(scheduler::run(
            service.clone(),
            Box::new(|_, ids| !ids.is_empty()),
            service.rx.lock().unwrap().take().unwrap(),
            fixed(transport),
            no_reader(),
        ));
        Self { attempts, worker }
    }

    pub async fn next(&mut self) -> Request {
        timeout(Duration::from_secs(10), self.attempts.recv())
            .await
            .expect("missing delivery")
            .expect("worker exited")
    }

    pub async fn quiet(&mut self, duration: Duration) {
        assert!(timeout(duration, self.attempts.recv()).await.is_err());
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

pub(super) fn fixture() -> (tempfile::TempDir, Arc<Notifications>) {
    let dir = crate::test_support::instance_dir();
    let service = Notifications::new(
        Arc::new(AuthStore::open(dir.path()).unwrap()),
        Arc::new(SettingsStore::open(dir.path()).unwrap()),
    );
    (dir, service)
}

#[test]
fn concurrent_policy_reads_preserve_the_arrival_snapshot() {
    let (_dir, service) = fixture();
    let revision = service.snapshot().unwrap().revision;
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            for _ in 0..1000 {
                assert!(service.policy.lock().unwrap().snapshot(revision).is_some());
            }
        });
        start.wait();
        for _ in 0..1000 {
            assert_eq!(service.snapshot().unwrap().revision, revision);
        }
    });
}

#[test]
fn status_reads_and_concurrent_reports_preserve_every_drop() {
    let (_dir, service) = fixture();
    let target = Target::external("hook".into(), 1);
    let mut view = [json!({"id":"hook", "revision":1})];
    let start = std::sync::Barrier::new(3);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                start.wait();
                for _ in 0..1000 {
                    service.report(&target, None);
                }
            });
        }
        start.wait();
        for _ in 0..1000 {
            service.include_status(&mut view);
        }
    });
    service.include_status(&mut view);
    assert_eq!(view[0]["dropped"], 2000);
}

#[test]
fn ingress_counts_batch_and_byte_overflow_only_for_matching_targets() {
    let (_dir, service) = fixture();
    service.auth.synthetic_target("hook");
    let mut mail = NewMail {
        account_id: "a".into(),
        account_name: "Private".into(),
        count: 1,
        messages: vec![message("A", true)],
    };
    let source_bytes = mail.account_id.len() + "current".len();
    mail.messages[0].from.address = "x".repeat(128 * 1024 - source_bytes - 1);
    service.route(&mail, "current", |_| true);
    mail.messages[0].from.address.push('x');
    service.route(&mail, "current", |_| true);
    service.route(&mail, "current", |_| false);
    service.route(&mail, "old", |_| true);
    mail.messages = vec![message("A", true); MAX_MESSAGES];
    service.route(&mail, "current", |_| true);
    mail.messages.push(message("B", true));
    service.route(&mail, "current", |_| true);
    assert_eq!(service.tx.capacity(), INPUT_CAPACITY - 2);
    assert_eq!(service.status.lock().unwrap()["hook"].dropped, 2);
}

#[tokio::test(start_paused = true)]
async fn overlapping_mail_in_flight_and_in_backoff_keeps_distinct_batches() {
    for in_flight in [true, false] {
        let (_dir, service) = fixture();
        service.auth.synthetic_target("hook");
        let mut receiver = Receiver::start(&service);
        enqueue(&service, &["A", "B"]);
        let first = receiver.next().await;
        assert_eq!(first.host, "example.test");
        assert_eq!(first.body["count"], 2);
        if in_flight {
            enqueue(&service, &["B", "C"]);
            receiver.quiet(Duration::from_secs(1)).await;
        }
        let limited = first
            .context
            .classify(http::StatusCode::TOO_MANY_REQUESTS, &[], Some(3));
        first.reply.send(limited).unwrap();
        receiver.quiet(Duration::from_secs(1)).await;
        if !in_flight {
            enqueue(&service, &["B", "C"]);
        }
        receiver.quiet(Duration::from_secs(1)).await;
        let retry = receiver.next().await;
        assert_eq!(retry.body, first.body);
        retry.reply.send(Outcome::Accepted).unwrap();
        let next = receiver.next().await;
        assert_eq!(next.body["count"], 1);
        assert_ne!(next.body["deliveryId"], first.body["deliveryId"]);
        next.reply.send(Outcome::Accepted).unwrap();
        receiver.quiet(display::LIFETIME).await;
    }
}

#[tokio::test(start_paused = true)]
async fn backoff_releases_a_global_slot_and_retries_obey_both_deadlines() {
    let (_dir, service) = fixture();
    for id in ["one", "two", "three", "four", "five"] {
        service.auth.synthetic_target(id);
    }
    let mut receiver = Receiver::start(&service);
    enqueue(&service, &["A"]);
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(receiver.next().await);
    }
    receiver.quiet(Duration::from_secs(1)).await;
    let first = held.pop().unwrap();
    let start = Instant::now();
    first.reply.send(Outcome::NotSent).unwrap();
    let fifth = receiver.next().await;
    assert_ne!(fifth.body["deliveryId"], first.body["deliveryId"]);
    assert!(start.elapsed() < Duration::from_secs(1));
    fifth.reply.send(Outcome::RateLimited(Some(300))).unwrap();
    for request in held {
        request.reply.send(Outcome::Unknown).unwrap();
    }
    for delay in [1, 6] {
        let retry = receiver.next().await;
        assert_eq!(retry.body, first.body);
        assert_eq!(start.elapsed().as_secs(), delay);
        retry.reply.send(Outcome::NotSent).unwrap();
    }
    receiver.quiet(display::LIFETIME).await;
}

#[tokio::test(start_paused = true)]
async fn queued_batches_expire_from_arrival_and_recent_ids_have_a_fixed_budget() {
    let (_dir, service) = fixture();
    service.auth.synthetic_target("hook");
    enqueue(&service, &["expired"]);
    advance(display::LIFETIME).await;
    let mut receiver = Receiver::start(&service);
    let ids = (0..4096).map(|i| i.to_string()).collect::<Vec<_>>();
    for chunk in ids.chunks(MAX_MESSAGES) {
        enqueue(
            &service,
            &chunk.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let request = receiver.next().await;
        assert_eq!(request.body["count"], chunk.len());
        request.reply.send(Outcome::Accepted).unwrap();
    }
    enqueue(&service, &["overflow"]);
    enqueue(&service, &["0", "4095"]);
    receiver.quiet(Duration::from_secs(2)).await;
    assert_eq!(service.status.lock().unwrap()["hook"].dropped, 2);
    advance(display::LIFETIME).await;
    enqueue(&service, &["0", "4095"]);
    let request = receiver.next().await;
    assert_eq!(request.body["count"], 2);
    request.reply.send(Outcome::Accepted).unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_sample_and_automatic_deliveries_share_one_robot_window() {
    for (destination, limit, window) in [
        (
            json!({"kind":"feishu", "url":"https://open.feishu.cn/open-apis/bot/v2/hook/shared", "signingKey":null}),
            5,
            1,
        ),
        (
            json!({"kind":"wecom", "url":"https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=shared"}),
            20,
            60,
        ),
    ] {
        let (_dir, service) = fixture();
        let owner = service.auth.test_owner().validated();
        for index in 0..limit {
            service
                .auth
                .synthetic_destination(&index.to_string(), destination.clone());
        }
        let mut receiver = Receiver::start(&service);
        let start = Instant::now();
        let (result, ()) = tokio::join!(service.test("0".into(), 1, owner.clone()), async {
            let sample = receiver.next().await;
            assert!(sample.body.to_string().contains("[Test]"));
            sample.reply.send(Outcome::RateLimited(None)).unwrap();
        });
        assert_eq!(result, "rateLimited");
        enqueue(&service, &["A"]);
        for _ in 1..limit {
            let request = receiver.next().await;
            assert!(!request.body.to_string().contains("[Test]"));
            request.reply.send(Outcome::Accepted).unwrap();
        }
        let wait = Duration::from_secs(window);
        assert!(start.elapsed() < wait);
        receiver.quiet(wait / 2).await;
        advance(wait / 2).await;
        let last = receiver.next().await;
        assert!(start.elapsed() >= wait);
        last.reply.send(Outcome::Accepted).unwrap();
        receiver.quiet(display::LIFETIME).await;
    }
}

#[tokio::test(start_paused = true)]
async fn bot_waits_are_minimums_and_never_extend_delivery_lifetime() {
    for (destination, code, body, hint, seconds) in [
        (
            json!({"kind":"feishu", "url":"https://open.feishu.cn/open-apis/bot/v2/hook/synthetic", "signingKey":null}),
            429,
            json!({"code":99991400}),
            Some(52),
            52,
        ),
        (
            json!({"kind":"wecom", "url":"https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=synthetic"}),
            200,
            json!({"errcode":45009}),
            None,
            60,
        ),
        (
            json!({"kind":"telegram", "token":"42:synthetic", "chatId":"-10001"}),
            429,
            json!({"ok":false,"error_code":429,"parameters":{"retry_after":12}}),
            Some(5),
            12,
        ),
    ] {
        let (_dir, service) = fixture();
        service.auth.synthetic_destination("bot", destination);
        let mut receiver = Receiver::start(&service);
        enqueue(&service, &["letter"]);
        let first = receiver.next().await;
        let outcome = first.context.classify(
            http::StatusCode::from_u16(code).unwrap(),
            &serde_json::to_vec(&body).unwrap(),
            hint,
        );
        let start = Instant::now();
        first.reply.send(outcome).unwrap();
        let wait = Duration::from_secs(seconds);
        receiver.quiet(wait - Duration::from_millis(1)).await;
        let retry = receiver.next().await;
        assert!(start.elapsed() >= wait);
        assert_eq!(retry.body, first.body);
        retry.reply.send(Outcome::RateLimited(Some(300))).unwrap();
        receiver.quiet(display::LIFETIME).await;
    }
}

#[tokio::test(start_paused = true)]
async fn sample_wait_blocks_other_targets_for_the_same_robot() {
    let (_dir, service) = fixture();
    let owner = service.auth.test_owner().validated();
    for id in ["one", "two"] {
        service.auth.synthetic_destination(id, json!({"kind":"wecom", "url":"https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=synthetic"}));
    }
    let mut receiver = Receiver::start(&service);
    let (result, ()) = tokio::join!(service.test("one".into(), 1, owner.clone()), async {
        receiver
            .next()
            .await
            .reply
            .send(Outcome::RateLimited(Some(60)))
            .unwrap();
    });
    assert_eq!(result, "rateLimited");
    let start = Instant::now();
    let (result, ()) = tokio::join!(
        service.test("two".into(), 1, owner),
        receiver.quiet(Duration::from_secs(1))
    );
    assert_eq!(result, "rateLimited");
    enqueue(&service, &["new"]);
    receiver.quiet(Duration::from_secs(58)).await;
    for _ in 0..2 {
        let request = receiver.next().await;
        assert!(start.elapsed() >= Duration::from_secs(60));
        request.reply.send(Outcome::Accepted).unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn terminal_wait_on_webhook_outlives_the_failed_job() {
    let (_dir, service) = fixture();
    service.auth.synthetic_target("hook");
    let mut receiver = Receiver::start(&service);
    enqueue(&service, &["first"]);
    for _ in 0..2 {
        receiver.next().await.reply.send(Outcome::NotSent).unwrap();
    }
    receiver
        .next()
        .await
        .reply
        .send(Outcome::RateLimited(Some(40)))
        .unwrap();
    enqueue(&service, &["second"]);
    receiver.quiet(Duration::from_secs(1)).await;
    let owner = service.auth.test_owner().validated();
    assert_eq!(service.test("hook".into(), 1, owner).await, "rateLimited");
    receiver.quiet(Duration::from_secs(38)).await;
    receiver.next().await.reply.send(Outcome::Accepted).unwrap();
}

#[tokio::test(start_paused = true)]
async fn failed_pause_is_isolated_until_a_new_revision() {
    let (dir, service) = fixture();
    let owner = service.auth.test_owner().validated();
    service.auth.synthetic_target("hook");
    let db = rusqlite::Connection::open(dir.path().join("auth/instance.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER fail BEFORE UPDATE ON notification_targets BEGIN SELECT RAISE(ABORT,'test'); END").unwrap();
    let mut receiver = Receiver::start(&service);
    enqueue(&service, &["first"]);
    receiver
        .next()
        .await
        .reply
        .send(Outcome::Suspend("configuration"))
        .unwrap();
    enqueue(&service, &["second"]);
    receiver.quiet(Duration::from_secs(10)).await;
    assert_eq!(service.test("hook".into(), 1, owner).await, "cancelled");
    db.execute_batch("DROP TRIGGER fail; UPDATE notification_targets SET revision=2")
        .unwrap();
    service
        .auth
        .prepare_notifications(mailx_core::NotificationRecovery::Intact)
        .unwrap();
    enqueue(&service, &["third"]);
    receiver.next().await.reply.send(Outcome::Accepted).unwrap();
}

#[tokio::test]
async fn shutdown_waits_for_a_blocking_authorization_to_release_the_instance() {
    let (_dir, service) = fixture();
    service.auth.synthetic_target("pending");
    let (started, mut observed) = mpsc::unbounded_channel();
    let (release, gate) = oneshot::channel();
    let gate = Mutex::new(Some(gate));
    let worker = tokio::spawn(scheduler::run(
        service.clone(),
        Box::new(move |_, _| {
            started.send(()).unwrap();
            gate.lock().unwrap().take().unwrap().blocking_recv().is_ok()
        }),
        service.rx.lock().unwrap().take().unwrap(),
        fixed(Arc::new(|_, _| panic!("shutdown cannot start a delivery"))),
        no_reader(),
    ));
    *service.worker.lock().unwrap() = Some(worker);
    enqueue(&service, &["pending"]);
    assert_eq!(
        timeout(Duration::from_secs(3), observed.recv())
            .await
            .unwrap(),
        Some(())
    );
    let drain = service.drain();
    tokio::pin!(drain);
    assert!(
        timeout(Duration::from_millis(50), &mut drain)
            .await
            .is_err()
    );
    release.send(()).unwrap();
    assert!(timeout(Duration::from_secs(3), drain).await.unwrap());
    assert_eq!(Arc::strong_count(&service), 1);
}

/// Hold the settings store exactly as a slow disk write does.
pub(super) struct SettingsWrite {
    release: Option<std::sync::mpsc::Sender<()>>,
    writer: Option<std::thread::JoinHandle<()>>,
}

impl SettingsWrite {
    pub fn begin(service: &Notifications) -> Self {
        let (entered, started) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let settings = service.settings.clone();
        let writer = std::thread::spawn(move || {
            settings
                .update_assistant(|_| {
                    entered.send(()).unwrap();
                    let _ = released.recv();
                    Ok::<_, mailx_core::AppError>(())
                })
                .unwrap();
        });
        started.recv().unwrap();
        Self {
            release: Some(release),
            writer: Some(writer),
        }
    }
}

impl Drop for SettingsWrite {
    fn drop(&mut self) {
        drop(self.release.take());
        let finished = self.writer.take().unwrap().join();
        if !std::thread::panicking() {
            finished.unwrap();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn arrivals_and_deliveries_continue_while_settings_are_being_written() {
    let (_dir, service) = fixture();
    service.auth.synthetic_target("hook");
    let mail = NewMail {
        account_id: "a".into(),
        account_name: "Private".into(),
        count: 1,
        messages: vec![message("A", true)],
    };
    let write = SettingsWrite::begin(&service);
    service.route(&mail, "current", |_| true);
    assert_eq!(service.tx.capacity(), INPUT_CAPACITY - 1);
    let mut receiver = Receiver::start(&service);
    let request = receiver.next().await;
    assert_eq!(request.body["count"], 1);
    request.reply.send(Outcome::Accepted).unwrap();
    drop(write);
}

#[tokio::test(start_paused = true)]
async fn unrelated_settings_writes_do_not_cancel_a_waiting_retry() {
    let (_dir, service) = fixture();
    service.auth.synthetic_target("hook");
    let mut receiver = Receiver::start(&service);
    enqueue(&service, &["A"]);
    let first = receiver.next().await;
    first.reply.send(Outcome::RateLimited(Some(3))).unwrap();
    receiver.quiet(Duration::from_secs(1)).await;
    for _ in 0..3 {
        service
            .settings
            .update_assistant(|_| Ok::<_, mailx_core::AppError>(()))
            .unwrap();
    }
    let retry = receiver.next().await;
    assert_eq!(retry.body["deliveryId"], first.body["deliveryId"]);
    retry.reply.send(Outcome::Accepted).unwrap();
}
