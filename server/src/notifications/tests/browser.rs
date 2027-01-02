mod coordination;
mod moves;
mod verification_codes;
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use channels::{Outcome, ResponseContext};
use chrono::Utc;
use push_wire::Subscription;
use uuid::Uuid;
use web_push_native::{
    Auth,
    p256::{
        SecretKey,
        elliptic_curve::{Generate, sec1::ToSec1Point},
    },
};

const SITE: &str = "https://primary.example";
const OTHER: &str = "https://other.example";

pub(super) fn incoming(prefix: &str, count: usize, age: i64) -> NewMail {
    let received = Utc::now() - chrono::Duration::seconds(age);
    let messages = (0..count)
        .map(|i| NewMailMessage {
            subject: "Your verification code".into(),
            received_at: received.to_rfc3339(),
            ..message(&format!("{prefix}{i}"), true)
        })
        .collect();
    NewMail {
        account_id: "a".into(),
        account_name: "Private".into(),
        count: count as u32,
        messages,
    }
}

pub(super) struct Device {
    secret: SecretKey,
    auth_secret: Auth,
}

impl Device {
    fn subscribe(auth: &AuthStore, session: &ValidatedSession, origin: &str, hint: bool) -> Self {
        Self::subscribe_for(
            auth,
            session,
            origin,
            hint,
            &Source {
                account_id: "a".into(),
                mailbox_source_id: "current".into(),
            },
        )
    }

    pub(super) fn subscribe_for(
        auth: &AuthStore,
        session: &ValidatedSession,
        origin: &str,
        hint: bool,
        source: &Source,
    ) -> Self {
        let (device, subscription) = Self::material();
        auth.synthetic_browser(session, origin, hint, subscription, source);
        device
    }

    fn material() -> (Self, Subscription) {
        let secret = SecretKey::generate();
        let salt = Auth::generate();
        let subscription = Subscription {
            endpoint: format!("https://push.example/{}", Uuid::new_v4()),
            p256dh: URL_SAFE_NO_PAD.encode(secret.public_key().to_sec1_point(false).as_bytes()),
            auth: URL_SAFE_NO_PAD.encode(salt),
        };
        (
            Self {
                secret,
                auth_secret: salt,
            },
            subscription,
        )
    }

    fn decode(&self, request: &channels::PreparedRequest) -> Option<Value> {
        let body =
            web_push_native::decrypt(request.body.clone(), &self.secret, &self.auth_secret).ok()?;
        assert_eq!(body.len(), push_wire::PADDED_BYTES);
        assert_eq!(request.body.len(), 86 + push_wire::PADDED_BYTES + 17);
        assert!(
            (1..=300).contains(
                &request.headers["ttl"]
                    .to_str()
                    .unwrap()
                    .parse::<u32>()
                    .unwrap()
            )
        );
        let payload: Value = serde_json::from_slice(&body).unwrap();
        if payload["kind"] == "verificationCode" {
            assert_eq!(payload.as_object().unwrap().len(), 6);
            assert_eq!(payload["version"], 2);
        } else {
            assert_eq!(payload.as_object().unwrap().len(), 4);
            assert_eq!(payload["version"], 1);
        }
        Some(payload)
    }
}

fn start(
    service: &Arc<Notifications>,
    transport: scheduler::Transport,
    recognize: Recognize,
) -> tokio::task::JoinHandle<()> {
    let input = service.rx.lock().unwrap().take().unwrap();
    tokio::spawn(scheduler::run(
        service.clone(),
        Box::new(|_, ids| !ids.is_empty()),
        input,
        fixed(transport),
        Arc::new(SyntheticReader(recognize)),
    ))
}

#[tokio::test]
async fn push_subscribers_share_five_reads_and_one_deadline_per_batch() {
    let dir = crate::test_support::instance_dir();
    let auth = Arc::new(AuthStore::open(dir.path()).unwrap());
    let owner = auth.test_owner().validated();
    let service = Notifications::new(
        auth.clone(),
        Arc::new(SettingsStore::open(dir.path()).unwrap()),
    );
    let first = Device::subscribe(&auth, &owner, SITE, true);
    let other = Device::subscribe(&auth, &owner, OTHER, true);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let transport: scheduler::Transport = Arc::new(move |request, context| {
        assert!(matches!(context, ResponseContext::WebPush));
        let data = first
            .decode(&request)
            .or_else(|| other.decode(&request))
            .unwrap();
        tx.send(data).unwrap();
        Box::pin(async { Outcome::Accepted })
    });
    let (read, mut reads) = mpsc::unbounded_channel();
    let worker = start(
        &service,
        transport,
        Arc::new(move |id| {
            read.send(id.clone()).unwrap();
            Box::pin(async move {
                if id.starts_with("timeout") {
                    std::future::pending::<()>().await;
                }
                id == "last5" || id == "recent0" || id == "old0"
            })
        }),
    );
    for (prefix, age, kind, expected) in [
        ("last", 0, "newMail", 5),
        ("recent", 0, "verificationMail", 5),
        ("old", 540, "newMail", 5),
        ("timeout", 0, "newMail", 1),
    ] {
        let mail = incoming(prefix, 6, age);
        let paths = service.route(&mail, "current", |_| true);
        let mut displays = Vec::new();
        for origin in [SITE, OTHER] {
            let decision = paths.notice(&service, &owner, origin).unwrap();
            assert_eq!(decision["decision"], "push");
            displays.push(decision["displayId"].clone());
        }
        for _ in 0..2 {
            let data = tokio::time::timeout(Duration::from_secs(4), rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(data["kind"], kind);
            assert_eq!(data["count"], 6);
            let index = displays
                .iter()
                .position(|id| *id == data["displayId"])
                .unwrap();
            displays.remove(index);
        }
        for i in 0..expected {
            assert_eq!(reads.try_recv().unwrap(), format!("{prefix}{i}"));
        }
        assert!(reads.try_recv().is_err());
    }
    worker.abort();
}

#[tokio::test]
async fn focus_suppresses_only_one_browser_while_six_external_targets_and_another_browser_receive()
{
    let dir = crate::test_support::instance_dir();
    let auth = Arc::new(AuthStore::open(dir.path()).unwrap());
    let owner = auth.test_owner().validated();
    let service = Notifications::new(
        auth.clone(),
        Arc::new(SettingsStore::open(dir.path()).unwrap()),
    );
    create_external_targets(&auth);
    let _desktop = Device::subscribe(&auth, &owner, SITE, true);
    let phone = Device::subscribe(&auth, &owner, OTHER, false);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let transport: scheduler::Transport = Arc::new(move |request, context| {
        let host = request.url.host_str().unwrap().to_owned();
        if matches!(context, ResponseContext::WebPush) {
            let data = phone.decode(&request).unwrap();
            assert_eq!(data["kind"], "newMail");
            assert_eq!(data["count"], 2);
        } else {
            let text = std::str::from_utf8(&request.body).unwrap();
            assert!(!text.contains("Private") && !text.contains("verification"));
        }
        tx.send(host).unwrap();
        Box::pin(async { Outcome::Accepted })
    });
    let mail = incoming("joint", 3, 0);
    let paths = service.route(&mail, "current", |id| id != "joint2");
    assert!(
        paths
            .notice(&service, &owner, "https://third.example")
            .is_none()
    );
    let notice = paths.notice(&service, &owner, SITE).unwrap();
    let id = serde_json::from_value(notice["displayId"].clone()).unwrap();
    assert!(!service.focus(&auth, id, &owner, OTHER));
    assert!(service.focus(&auth, id, &owner, SITE));
    assert!(!service.focus(&auth, id, &owner, SITE));
    let worker = start(
        &service,
        transport,
        Arc::new(|_| panic!("no authorized reader")),
    );
    let mut hosts = std::collections::HashSet::new();
    for _ in 0..7 {
        assert!(
            hosts.insert(
                tokio::time::timeout(Duration::from_secs(4), rx.recv())
                    .await
                    .unwrap()
                    .unwrap()
            )
        );
    }
    assert!(hosts.contains("push.example"));
    worker.abort();
}

#[tokio::test]
async fn queue_saturation_never_reverts_to_a_legacy_preview() {
    let dir = crate::test_support::instance_dir();
    let auth = Arc::new(AuthStore::open(dir.path()).unwrap());
    let owner = auth.test_owner().validated();
    let service = Notifications::new(
        auth.clone(),
        Arc::new(SettingsStore::open(dir.path()).unwrap()),
    );
    let grant = auth.synthetic_push(&owner, SITE, true);
    let mail = incoming("fallback", 1, 0);
    for _ in 0..INPUT_CAPACITY {
        service.route(&mail, "current", |_| true);
    }
    let paths = service.route(&mail, "current", |_| true);
    let notice = paths.notice(&service, &owner, SITE).unwrap();
    assert_eq!(notice["decision"], "countOnly");
    assert_eq!(notice.as_object().unwrap().len(), 3);
    let id = serde_json::from_value(notice["displayId"].clone()).unwrap();
    assert!(service.focus(&auth, id, &owner, SITE));
    assert_eq!(
        paths.notice(&service, &owner, SITE).unwrap()["decision"],
        "silent"
    );
    let paths = service.route(&mail, "current", |_| true);
    auth.expire_web_push(&grant.id, grant.revision).unwrap();
    assert_eq!(
        paths.notice(&service, &owner, SITE).unwrap()["decision"],
        "silent"
    );
    assert!(
        service
            .route(&mail, "current", |_| true)
            .notice(&service, &owner, SITE)
            .is_none()
    );
}

#[tokio::test]
async fn push_retries_keep_one_notice_and_expiry_stops_only_that_device() {
    let dir = crate::test_support::instance_dir();
    let auth = Arc::new(AuthStore::open(dir.path()).unwrap());
    let owner = auth.test_owner().validated();
    let settings = Arc::new(SettingsStore::open(dir.path()).unwrap());
    let service = Notifications::new(auth.clone(), settings);
    let device = Device::subscribe(&auth, &owner, SITE, true);
    let grant = auth.synthetic_push(&owner, SITE, true);
    create_external_targets(&auth);
    let (sent, mut requests) = mpsc::unbounded_channel();
    let (published, mut external) = mpsc::unbounded_channel();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let transport: scheduler::Transport = Arc::new(move |request, context| {
        if !matches!(context, ResponseContext::WebPush) {
            published
                .send(request.url.host_str().unwrap().to_owned())
                .unwrap();
            return Box::pin(async { Outcome::Accepted });
        }
        let payload = device.decode(&request).unwrap();
        let ttl = request.headers["ttl"]
            .to_str()
            .unwrap()
            .parse::<u32>()
            .unwrap();
        let status = match calls.fetch_add(1, Ordering::Relaxed) {
            0 | 1 => http::StatusCode::TOO_MANY_REQUESTS,
            2 => http::StatusCode::CREATED,
            3 => http::StatusCode::GONE,
            _ => panic!("unexpected duplicate push"),
        };
        sent.send((payload, ttl)).unwrap();
        Box::pin(async move { context.classify(status, &[], Some(1)) })
    });
    let (read, mut reads) = mpsc::unbounded_channel();
    let worker = start(
        &service,
        transport,
        Arc::new(move |email| {
            read.send(email).unwrap();
            Box::pin(async { true })
        }),
    );
    assert_eq!(service.test_push(grant, owner.clone()).await, "rateLimited");
    assert_eq!(requests.recv().await.unwrap().0["kind"], "test");
    assert!(reads.try_recv().is_err());
    for prefix in ["limited", "expired", "after"] {
        let mail = incoming(prefix, 3, 0);
        let paths = service.route(&mail, "current", |id| !id.ends_with('2'));
        let event = paths.notice(&service, &owner, SITE);
        let mut hosts = std::collections::HashSet::new();
        for _ in 0..6 {
            let host = tokio::time::timeout(Duration::from_secs(4), external.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(hosts.insert(host));
        }
        if prefix == "after" {
            assert!(event.is_none());
            break;
        }
        let (notice, ttl) = tokio::time::timeout(Duration::from_secs(4), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(notice["displayId"], event.unwrap()["displayId"]);
        assert_eq!(notice["count"], 2);
        assert_eq!(notice["kind"], "verificationMail");
        if prefix == "limited" {
            let (retry, remaining) = tokio::time::timeout(Duration::from_secs(4), requests.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(retry, notice);
            assert!(remaining < ttl);
        } else {
            tokio::time::timeout(Duration::from_secs(2), async {
                while auth.push_grants().is_none_or(|g| !g.is_empty()) {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }
        for i in 0..2 {
            assert_eq!(reads.try_recv().unwrap(), format!("{prefix}{i}"));
        }
    }
    assert!(reads.try_recv().is_err());
    assert!(requests.try_recv().is_err());
    assert!(external.try_recv().is_err());
    assert_eq!(service.status.lock().unwrap().len(), 6);
    worker.abort();
}

#[tokio::test]
async fn revoking_one_waiting_browser_preserves_the_other_read_and_revoking_both_cancels_it() {
    let dir = crate::test_support::instance_dir();
    let auth = Arc::new(AuthStore::open(dir.path()).unwrap());
    let owner = auth.test_owner().validated();
    let service = Notifications::new(
        auth.clone(),
        Arc::new(SettingsStore::open(dir.path()).unwrap()),
    );
    let _first = Device::subscribe(&auth, &owner, SITE, true);
    let second = Device::subscribe(&auth, &owner, OTHER, true);
    let first_grant = auth.synthetic_push(&owner, SITE, true);
    let second_grant = auth.synthetic_push(&owner, OTHER, true);
    let (sent, mut received) = mpsc::unbounded_channel();
    let (read, mut starts) = mpsc::unbounded_channel();
    let worker = start(
        &service,
        Arc::new(move |request, _| {
            sent.send(second.decode(&request).unwrap()).unwrap();
            Box::pin(async { Outcome::Accepted })
        }),
        Arc::new(move |id| {
            let (finish, rx) = oneshot::channel();
            read.send((id, finish)).unwrap();
            Box::pin(async { rx.await.unwrap() })
        }),
    );
    service.route(&incoming("one", 1, 0), "current", |_| true);
    let (id, finish) = tokio::time::timeout(Duration::from_secs(3), starts.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(id, "one0");
    auth.expire_web_push(&first_grant.id, first_grant.revision)
        .unwrap();
    finish.send(true).unwrap();
    let notice = tokio::time::timeout(Duration::from_secs(3), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(notice["kind"], "verificationMail");
    service.route(&incoming("two", 1, 0), "current", |_| true);
    let (id, mut finish) = tokio::time::timeout(Duration::from_secs(3), starts.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(id, "two0");
    auth.expire_web_push(&second_grant.id, second_grant.revision)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), finish.closed())
        .await
        .unwrap();
    assert!(received.try_recv().is_err());
    assert!(starts.try_recv().is_err());
    worker.abort();
}

#[tokio::test]
async fn different_prior_deliveries_preserve_newest_first_across_devices() {
    let dir = crate::test_support::instance_dir();
    let auth = Arc::new(AuthStore::open(dir.path()).unwrap());
    let owner = auth.test_owner().validated();
    let service = Notifications::new(
        auth.clone(),
        Arc::new(SettingsStore::open(dir.path()).unwrap()),
    );
    let first = Device::subscribe(&auth, &owner, SITE, true);
    let grant = auth.synthetic_push(&owner, SITE, true);
    let second = Device::subscribe(&auth, &owner, OTHER, true);
    let previous = Display::new(&grant, false, VerificationMode::Hint, Instant::now());
    let source = Source {
        account_id: "a".into(),
        mailbox_source_id: "current".into(),
    };
    assert!(service.registry.lock().unwrap().reserve(
        &previous,
        &source,
        &mut vec!["recent0".into()],
        None
    ));
    let (tx, mut notices) = mpsc::unbounded_channel();
    let (read, mut reads) = mpsc::unbounded_channel();
    let worker = start(
        &service,
        Arc::new(move |request, _| {
            if let Some(notice) = first.decode(&request) {
                assert_eq!(notice["kind"], "newMail");
                tx.send(notice["count"].as_u64().unwrap()).unwrap();
            } else {
                let notice = second.decode(&request).unwrap();
                assert_eq!(notice["kind"], "verificationMail");
                tx.send(notice["count"].as_u64().unwrap()).unwrap();
            }
            Box::pin(async { Outcome::Accepted })
        }),
        Arc::new(move |id| {
            read.send(id.clone()).unwrap();
            Box::pin(async move { id == "recent0" || id == "recent5" })
        }),
    );
    // POP3 can enumerate the newest delivery last. Equal timestamps keep their order.
    let mut mail = incoming("recent", 6, 10);
    mail.messages[0].received_at = Utc::now().to_rfc3339();
    mail.messages.rotate_left(1);
    service.route(&mail, "current", |_| true);
    let mut counts = Vec::new();
    for _ in 0..2 {
        counts.push(
            tokio::time::timeout(Duration::from_secs(4), notices.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    counts.sort_unstable();
    assert_eq!(counts, [5, 6]);
    for i in 0..5 {
        assert_eq!(reads.try_recv().unwrap(), format!("recent{i}"));
    }
    assert!(reads.try_recv().is_err());
    worker.abort();
}

#[tokio::test]
async fn a_settings_write_cannot_silence_a_subscribed_browser() {
    let dir = crate::test_support::instance_dir();
    let auth = Arc::new(AuthStore::open(dir.path()).unwrap());
    let owner = auth.test_owner().validated();
    let service = Notifications::new(
        auth.clone(),
        Arc::new(SettingsStore::open(dir.path()).unwrap()),
    );
    Device::subscribe(&auth, &owner, SITE, false);
    let write = scheduling::SettingsWrite::begin(&service);
    let routes = service.route(&incoming("m", 1, 0), "current", |_| true);
    let notice = routes.notice(&service, &owner, SITE).unwrap();
    assert_eq!(notice["decision"], "push");
    drop(write);
}
