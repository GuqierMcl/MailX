use super::*;
mod browser;
mod external;
mod mailbox;
mod scheduling;
use channels::RateLimit;
use futures_util::future::BoxFuture;
use uuid::Uuid;
use zeroize::Zeroizing;

use mailx_core::{NewMailMessage, NotificationScope, NotificationSettings, mail::MailAddress};
use std::time::Duration;
use tokio::time::Instant;

type Recognize = Arc<dyn Fn(String) -> BoxFuture<'static, bool> + Send + Sync>;
struct SyntheticReader(Recognize);

impl verification::Verifier for SyntheticReader {
    fn recognize(&self, email: String) -> BoxFuture<'_, Option<Zeroizing<String>>> {
        let read = (self.0)(email);
        Box::pin(async move { read.await.then(|| Zeroizing::new("001234".to_owned())) })
    }

    fn cached(&self, _: &Source, _: &str) -> Option<(Uuid, Zeroizing<String>)> {
        Some((Uuid::nil(), Zeroizing::new("001234".to_owned())))
    }
}

fn no_reader() -> Arc<SyntheticReader> {
    Arc::new(SyntheticReader(Arc::new(|_| {
        panic!("unexpected email read")
    })))
}

/// A network whose route never changes.
fn fixed(transport: scheduler::Transport) -> scheduler::Network {
    Arc::new(move || Ok(transport.clone()))
}

fn message(id: &str, priority: bool) -> NewMailMessage {
    NewMailMessage {
        email_id: id.into(),
        from: MailAddress {
            name: Some("Private".into()),
            address: format!("{id}@example.test"),
        },
        subject: "Private".into(),
        received_at: String::new(),
        is_priority: priority,
        in_main_list: true,
    }
}

fn arrival(policy: &Policy, revision: u64) -> Arrival {
    let mail = NewMail {
        account_id: "a".into(),
        account_name: "Private".into(),
        count: 9,
        messages: vec![
            message("one", true),
            message("two", false),
            message("one", true),
            message("unverified", true),
        ],
    };
    let source = Source {
        account_id: "a".into(),
        mailbox_source_id: "current".into(),
    };
    Arrival::capture(&mail, source, policy.snapshot(revision).unwrap(), |id| {
        id != "unverified"
    })
    .unwrap()
}

#[test]
fn hidden_preview_keeps_only_verified_distinct_ids_and_obeys_legacy_priority() {
    let mut policy = Policy::default();
    let mut prefs = NotificationSettings {
        enabled: true,
        show_preview: false,
        scope: NotificationScope::All,
        ..Default::default()
    };
    policy.publish(1, prefs.clone());
    let first = arrival(&policy, 1).filter().unwrap();
    assert_eq!(first.ids, ["one", "two"]);
    prefs.priority_only = true;
    policy.publish(2, prefs.clone());
    assert_eq!(arrival(&policy, 2).filter().unwrap().ids, ["one"]);
    prefs.muted_senders.push("one@example.test".into());
    policy.publish(3, prefs);
    assert!(arrival(&policy, 3).filter().is_none());
}

#[test]
fn revision_gaps_transient_mutes_and_account_invalidations_cannot_revive_a_job() {
    let mut policy = Policy::default();
    let prefs = NotificationSettings {
        enabled: true,
        ..Default::default()
    };
    policy.publish(1, prefs.clone());
    let batch = arrival(&policy, 1).filter().unwrap();
    let eligible = |p: &Policy| {
        p.changes_since(&batch.arrival).is_some_and(|changes| {
            batch
                .arrival
                .retain_eligible(&changes, &mut batch.ids.clone())
        })
    };
    policy.publish(2, prefs.clone());
    policy.publish(
        1,
        NotificationSettings {
            enabled: false,
            ..Default::default()
        },
    );
    policy.invalidate("b");
    assert!(eligible(&policy));
    let mut muted = prefs.clone();
    muted.muted_accounts.push("a".into());
    policy.publish(3, muted);
    policy.publish(4, prefs.clone());
    assert!(!eligible(&policy));
    let batch = arrival(&policy, 4).filter().unwrap();
    policy.publish(6, prefs);
    assert!(policy.changes_since(&batch.arrival).is_none());
    let batch = arrival(&policy, 6).filter().unwrap();
    policy.invalidate("");
    assert!(policy.changes_since(&batch.arrival).is_none());
}

#[test]
fn rate_limits_are_shared_and_reservations_are_atomic() {
    let robot = || RateLimit {
        key: [1; 32],
        per_second: 1,
        per_minute: 2,
    };
    let other = || RateLimit {
        key: [2; 32],
        per_second: 1,
        per_minute: 0,
    };
    let mut limits = limits::Limits::default();
    let start = Instant::now();
    let second = start + Duration::from_secs(1);
    assert!(limits.reserve(&[robot()], start).is_ok());
    assert_eq!(limits.reserve(&[other(), robot()], start), Err(second));
    assert!(limits.reserve(&[other()], start).is_ok());
    assert!(limits.reserve(&[robot()], second).is_ok());
    assert_eq!(
        limits.reserve(&[robot()], second),
        Err(start + Duration::from_secs(60))
    );
    assert!(
        limits
            .reserve(&[robot()], start + Duration::from_secs(60))
            .is_ok()
    );
}

#[tokio::test]
async fn overlapping_arrivals_retry_only_the_limited_receiver_with_frozen_contents() {
    let dir = crate::test_support::instance_dir();
    let auth = Arc::new(AuthStore::open(dir.path()).unwrap());
    let settings = Arc::new(SettingsStore::open(dir.path()).unwrap());
    let service = Notifications::new(auth.clone(), settings);
    for id in ["slow", "fast"] {
        auth.synthetic_target(id);
    }
    let (events, mut observed) = mpsc::unbounded_channel();
    let slow_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let transport: scheduler::Transport = Arc::new(move |request, context| {
        let id = request.url.path().to_owned();
        let limited = id == "/slow" && slow_calls.fetch_add(1, Ordering::Relaxed) == 0;
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let events = events.clone();
        Box::pin(async move {
            events.send((id, body)).unwrap();
            let status = if limited {
                http::StatusCode::TOO_MANY_REQUESTS
            } else {
                http::StatusCode::OK
            };
            context.classify(status, &[], None)
        })
    });
    enqueue(&service, &["A", "B"]);
    enqueue(&service, &["B", "C"]);

    assert!(observed.try_recv().is_err());
    let rx = service.rx.lock().unwrap().take().unwrap();
    let worker = tokio::spawn(scheduler::run(
        service.clone(),
        Box::new(|_, _| true),
        rx,
        fixed(transport),
        no_reader(),
    ));
    let mut fast = Vec::new();
    let mut slow = Vec::new();
    for _ in 0..5 {
        let (id, body) = tokio::time::timeout(Duration::from_secs(5), observed.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(!body.to_string().contains("Private"));
        if id == "/fast" {
            fast.push(body);
        } else {
            slow.push(body);
        }
    }
    assert_eq!(fast.len(), 2);
    assert_eq!(fast[0]["count"], 2);
    assert_eq!(fast[1]["count"], 1);
    assert_eq!(slow[0], slow[1]);
    assert_eq!(slow[2]["count"], 1);
    assert_ne!(fast[0]["deliveryId"], slow[0]["deliveryId"]);
    worker.abort();
    let _ = worker.await;
}

#[test]
fn reset_and_recovery_are_durable_even_without_a_browser_session() {
    let dir = crate::test_support::instance_dir();
    let auth = AuthStore::open(dir.path()).unwrap();
    auth.test_owner();
    auth.synthetic_target("enabled");
    let source = Source {
        account_id: "a".into(),
        mailbox_source_id: "current".into(),
    };
    let authorized = || {
        auth.with_delivery("enabled", 1, None, Some(&source), |_| ())
            .is_ok()
    };
    assert!(authorized());
    let db = rusqlite::Connection::open(dir.path().join("auth/instance.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER fail BEFORE UPDATE ON notification_targets BEGIN SELECT RAISE(ABORT,'test'); END").unwrap();
    assert!(
        auth.prepare_notifications(mailx_core::NotificationRecovery::Delivery)
            .is_err()
    );
    assert!(auth.reset_owner("owner@example.test", "MailX").is_err());
    assert!(authorized());
    db.execute_batch("DROP TRIGGER fail").unwrap();
    auth.reset_owner("owner@example.test", "MailX").unwrap();
    assert!(!authorized());
    drop(auth);
    let auth = AuthStore::open(dir.path()).unwrap();
    auth.prepare_notifications(mailx_core::NotificationRecovery::Intact)
        .unwrap();
    assert!(auth.notification_grants().unwrap().is_empty());
}

fn enqueue(service: &Notifications, ids: &[&str]) {
    let mail = NewMail {
        account_id: "a".into(),
        account_name: "Private".into(),
        count: ids.len() as u32,
        messages: ids.iter().map(|id| message(id, true)).collect(),
    };
    let source = Source {
        account_id: "a".into(),
        mailbox_source_id: "current".into(),
    };
    let arrival = Arrival::capture(&mail, source, service.snapshot().unwrap(), |_| true).unwrap();
    let targets = service
        .auth
        .notification_grants()
        .unwrap()
        .iter()
        .map(|grant| Target::external(grant.id.clone(), grant.revision))
        .collect();
    service
        .tx
        .try_send(Dispatch::Incoming(arrival, targets))
        .unwrap();
}

#[tokio::test]
async fn independent_external_channels_limit_each_robot_and_stop_stale_retries() {
    let dir = crate::test_support::instance_dir();
    let auth = Arc::new(AuthStore::open(dir.path()).unwrap());
    let session = auth.test_owner().validated();
    let settings = Arc::new(SettingsStore::open(dir.path()).unwrap());
    let service = Notifications::new(auth.clone(), settings);
    create_external_targets(&auth);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let transport: scheduler::Transport = Arc::new(move |request, context| {
        let receiver = request.url.host_str().unwrap().to_owned();
        let report = tx.clone();
        Box::pin(async move {
            let result = external_receipt(&receiver, context);
            report.send((receiver, result)).unwrap();
            result
        })
    });
    let input = service.rx.lock().unwrap().take().unwrap();
    let worker = tokio::spawn(scheduler::run(
        service.clone(),
        Box::new(|_, _| true),
        input,
        fixed(transport),
        no_reader(),
    ));
    enqueue(&service, &["A"]);
    let mut responses = HashMap::new();
    for _ in 0..6 {
        let (receiver, outcome) = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(responses.insert(receiver, outcome).is_none());
    }
    assert_eq!(
        responses.remove("open.feishu.cn"),
        Some(channels::Outcome::RateLimited(None))
    );
    assert!(
        responses
            .values()
            .all(|o| *o == channels::Outcome::Accepted)
    );
    let target = crate::auth::notifications::TargetRef {
        id: "feishu".into(),
        revision: 1,
        proof: None,
    };
    auth.change_notification_target(
        &session,
        "test",
        None,
        crate::auth::notifications::Action::Disable,
        &target,
    )
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(1200), rx.recv())
            .await
            .is_err()
    );
    let view = auth.notification_targets(&session).unwrap();
    assert!(
        view.iter()
            .all(|value| !value.to_string().contains("synthetic")
                && !value.to_string().contains("sample-")
                && !value.to_string().contains("-1024"))
    );
    let deletion = crate::auth::notifications::TargetRef {
        id: "bark".into(),
        revision: 1,
        proof: Some(crate::auth::LocalProof {
            password: crate::auth::TEST_OWNER_PASSPHRASE.into(),
            totp_code: None,
        }),
    };
    auth.change_notification_target(
        &session,
        "test",
        None,
        crate::auth::notifications::Action::Delete,
        &deletion,
    )
    .unwrap();
    assert!(
        auth.with_delivery("bark", 1, Some(&session), None, |_| ())
            .is_err()
    );
    worker.abort();
    let _ = worker.await;
}

fn create_external_targets(auth: &AuthStore) {
    auth.synthetic_target("hook");
    for destination in external_destinations() {
        let id = destination["kind"].as_str().unwrap().to_owned();
        auth.synthetic_destination(&id, destination);
    }
}

fn external_destinations() -> [Value; 5] {
    [
        json!({"kind":"feishu","url":"https://open.feishu.cn/open-apis/bot/v2/hook/synthetic","signingKey":"sample-key"}),
        json!({"kind":"bark","url":"https://bark.example.test","deviceKey":"sample-device"}),
        json!({"kind":"wecom","url":"https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=synthetic"}),
        json!({"kind":"telegram","token":"123:synthetic","chatId":"-1024"}),
        json!({"kind":"ntfy","url":"https://ntfy.example.test","topic":"sample-topic","token":"sample-token"}),
    ]
}

fn external_receipt(receiver: &str, context: channels::ResponseContext) -> channels::Outcome {
    let receipt = match receiver {
        "open.feishu.cn" => json!({"code":11232}),
        "api.telegram.org" => {
            json!({"ok":true,"result":{"message_id":1,"chat":{"id":-1024}}})
        }
        "qyapi.weixin.qq.com" => json!({"errcode":0}),
        "bark.example.test" => json!({"code":200}),
        "ntfy.example.test" => json!({"event":"message","topic":"sample-topic","id":"1"}),
        _ => Value::Null,
    };
    context.classify(
        http::StatusCode::OK,
        &serde_json::to_vec(&receipt).unwrap(),
        None,
    )
}

#[test]
fn transient_sender_mute_only_removes_the_affected_message() {
    let mut policy = Policy::default();
    let prefs = NotificationSettings {
        scope: NotificationScope::All,
        ..Default::default()
    };
    policy.publish(1, prefs.clone());
    let batch = arrival(&policy, 1).filter().unwrap();
    let mut muted = prefs.clone();
    muted.muted_senders.push("two@example.test".into());
    policy.publish(2, muted);
    policy.publish(3, prefs);
    let mut ids = batch.ids;
    let changes = policy.changes_since(&batch.arrival).unwrap();
    assert!(batch.arrival.retain_eligible(&changes, &mut ids));
    assert_eq!(ids, ["one"]);
}

#[tokio::test]
async fn stalled_destination_has_bounded_backlog_and_does_not_block_healthy_delivery() {
    let dir = crate::test_support::instance_dir();
    let auth = Arc::new(AuthStore::open(dir.path()).unwrap());
    let session = auth.test_owner().validated();
    let service = Notifications::new(
        auth.clone(),
        Arc::new(SettingsStore::open(dir.path()).unwrap()),
    );
    auth.synthetic_target("stalled");
    auth.synthetic_target("healthy");
    let (attempts, mut receiver) = mpsc::unbounded_channel();
    let (release, stopped) = tokio::sync::watch::channel(());
    let transport: scheduler::Transport = Arc::new(move |request, _| {
        let stalled = request.url.path() == "/stalled";
        attempts.send(stalled).unwrap();
        let mut signal = stopped.clone();
        Box::pin(async move {
            if stalled {
                signal.changed().await.unwrap();
                return channels::Outcome::Suspend("credentials");
            }
            channels::Outcome::Accepted
        })
    });
    let input = service.rx.lock().unwrap().take().unwrap();
    let worker = tokio::spawn(scheduler::run(
        service.clone(),
        Box::new(|_, _| true),
        input,
        fixed(transport),
        no_reader(),
    ));
    async fn next(rx: &mut mpsc::UnboundedReceiver<bool>) -> bool {
        tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap()
    }
    enqueue(&service, &["first"]);
    assert_ne!(next(&mut receiver).await, next(&mut receiver).await);
    for i in 0..24 {
        enqueue(&service, &[&format!("mail-{i}")]);
        assert!(!next(&mut receiver).await);
    }
    assert_eq!(service.status.lock().unwrap()["stalled"].dropped, 8);
    auth.change_notification_target(
        &session,
        "test",
        None,
        crate::auth::notifications::Action::Disable,
        &crate::auth::notifications::TargetRef {
            id: "stalled".into(),
            revision: 1,
            proof: None,
        },
    )
    .unwrap();
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while service.status.lock().unwrap()["stalled"].last.is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut view = auth.notification_targets(&session).unwrap();
    service.include_status(&mut view);
    let stalled = view
        .iter()
        .find(|target| target["id"] == "stalled")
        .unwrap();
    assert_eq!(stalled["state"], "disabled");
    assert!(stalled["lastResult"].is_null());
    assert!(receiver.try_recv().is_err());
    worker.abort();
}
