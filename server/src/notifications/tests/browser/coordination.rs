use super::*;
use crate::notifications::tests::{mailbox::Mailbox, scheduling::fixture};
use std::collections::HashSet;
use tokio::time::{advance, timeout};

#[tokio::test(start_paused = true)]
async fn fallback_claim_is_exclusive_and_honors_focus_expiry_and_revocation() {
    let (_dir, service) = fixture();
    let auth = &service.auth;
    let owner = auth.test_owner().validated();
    let mailbox = Mailbox::new();
    Device::subscribe_for(auth, &owner, SITE, true, &mailbox.source);
    let grant = auth.push_grants().unwrap()[0].clone();
    let mail = mailbox.arrival();
    let _occupied = service.tx.try_reserve_many(INPUT_CAPACITY).unwrap();
    let route = || service.route(&mail, &mailbox.source.mailbox_source_id, |_| true);
    let fallback = |routes: &Routes| {
        let notice = routes.notice(&service, &owner, SITE).unwrap();
        assert_eq!(notice["decision"], "countOnly");
        assert_eq!(notice.as_object().unwrap().len(), 3);
        serde_json::from_value::<Uuid>(notice["displayId"].clone()).unwrap()
    };
    let claim = |id| service.claim(auth, &mailbox.core, id, &owner, SITE);
    let focused = fallback(&route());
    assert_eq!(claim(focused), None);
    assert!(service.focus(auth, focused, &owner, SITE));
    let late = route();
    let expired = fallback(&late);
    for _ in 1..16 {
        fallback(&route());
    }
    assert_eq!(
        route().notice(&service, &owner, SITE).unwrap()["decision"],
        "silent"
    );
    advance(Duration::from_secs(10)).await;
    assert_eq!(claim(focused), None);
    assert_eq!(
        late.notice(&service, &owner, SITE).unwrap()["decision"],
        "silent"
    );
    assert_eq!(claim(expired), None);

    let shared = route();
    let id = fallback(&shared);
    service.wait_for_focus(id, &owner, SITE).await;
    assert!(!service.focus(auth, id, &owner, SITE));
    assert_eq!(service.claim(auth, &mailbox.core, id, &owner, OTHER), None);
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let tab = || {
        let service = service.clone();
        let core = mailbox.core.clone();
        let owner = owner.clone();
        let barrier = barrier.clone();
        tokio::task::spawn_blocking(move || {
            barrier.wait();
            service.claim(&service.auth, &core, id, &owner, SITE)
        })
    };
    let (first, second) = tokio::join!(tab(), tab());
    let mut results = [first.unwrap(), second.unwrap()];
    results.sort();
    assert_eq!(results, [None, Some(2)]);
    assert_eq!(
        shared.notice(&service, &owner, SITE).unwrap()["decision"],
        "silent"
    );
    let duplicate = fallback(&route());
    service.wait_for_focus(duplicate, &owner, SITE).await;
    assert_eq!(claim(duplicate), None);
    let revoked = fallback(&route());
    auth.expire_web_push(&grant.id, grant.revision).unwrap();
    assert!(!service.focus(auth, revoked, &owner, SITE));
    service.wait_for_focus(revoked, &owner, SITE).await;
    assert_eq!(claim(revoked), None);
    assert!(route().notice(&service, &owner, SITE).is_none());
}

#[test]
fn zero_push_external_and_combined_routes_use_the_same_eligible_set() {
    for (push, external) in [(false, false), (true, false), (false, true), (true, true)] {
        let (_dir, service) = fixture();
        let owner = service.auth.test_owner().validated();
        if push {
            service.auth.synthetic_push(&owner, SITE, true);
        }
        if external {
            create_external_targets(&service.auth);
        }
        service
            .settings
            .patch(mailx_core::SettingsPatch {
                notifications: Some(NotificationSettings {
                    muted_senders: vec!["candidate1@example.test".into()],
                    scope: NotificationScope::PriorityOnly,
                    show_preview: false,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        let mut mail = incoming("candidate", 6, 0);
        mail.messages[2].is_priority = false;
        mail.messages[3] = mail.messages[0].clone();
        let verified = |id: &str| id != "candidate4";
        let source = Source {
            account_id: mail.account_id.clone(),
            mailbox_source_id: "current".into(),
        };
        let direct =
            Arrival::capture(&mail, source, service.snapshot().unwrap(), verified).unwrap();
        assert_eq!(direct.filtered_ids(), ["candidate0", "candidate5"]);
        let paths = service.route(&mail, "current", verified);
        let notice = paths.notice(&service, &owner, SITE);
        assert_eq!(notice.is_some(), push);
        let mut input = service.rx.lock().unwrap().take().unwrap();
        if push || external {
            let Dispatch::Incoming(arrival, targets) = input.try_recv().unwrap() else {
                panic!("expected an arrival");
            };
            assert_eq!(arrival.filtered_ids(), direct.filtered_ids());
            assert!(arrival.candidates.is_empty());
            assert_eq!(targets.len(), usize::from(push) + 6 * usize::from(external));
        }
        assert!(input.try_recv().is_err());
    }
}

#[tokio::test(start_paused = true)]
async fn mixed_permissions_deliver_one_count_per_device_and_six_external_targets() {
    let (_dir, service) = fixture();
    let owner = service.auth.test_owner().validated();
    create_external_targets(&service.auth);
    let authorized = Device::subscribe(&service.auth, &owner, SITE, true);
    let ordinary = Device::subscribe(&service.auth, &owner, OTHER, false);
    let (tx, mut received) = mpsc::unbounded_channel();
    let (read, mut reads) = mpsc::unbounded_channel();
    let worker = start(
        &service,
        Arc::new(move |request, context| {
            if matches!(context, ResponseContext::WebPush) {
                let (origin, data) = match authorized.decode(&request) {
                    Some(data) => (SITE, data),
                    None => (OTHER, ordinary.decode(&request).unwrap()),
                };
                tx.send((origin.to_owned(), data)).unwrap();
            } else {
                let body = std::str::from_utf8(&request.body).unwrap();
                assert!(body.contains("2 new"));
                for marker in ["Private", "verification", "mixed", "@example.test"] {
                    assert!(!body.contains(marker));
                }
                tx.send((request.url.host_str().unwrap().to_owned(), Value::Null))
                    .unwrap();
            }
            Box::pin(async { Outcome::Accepted })
        }),
        Arc::new(move |id| {
            read.send(id.clone()).unwrap();
            Box::pin(async move { id == "mixed0" })
        }),
    );
    let mut mail = incoming("mixed", 3, 0);
    mail.messages[2] = mail.messages[0].clone();
    let paths = service.route(&mail, "current", |_| true);
    let mut recipients = HashSet::new();
    let mut displays = HashSet::new();
    for _ in 0..8 {
        let (target, data) = timeout(Duration::from_secs(4), received.recv())
            .await
            .unwrap()
            .unwrap();
        if !data.is_null() {
            let expected = if target == SITE {
                "verificationMail"
            } else {
                "newMail"
            };
            assert_eq!(data["kind"], expected);
            assert_eq!(data["count"], 2);
            let notice = paths.notice(&service, &owner, &target).unwrap();
            assert_eq!(notice["decision"], "push");
            assert_eq!(data["displayId"], notice["displayId"]);
            assert!(displays.insert(data["displayId"].clone()));
        }
        assert!(recipients.insert(target));
    }
    assert_eq!(displays.len(), 2);
    assert_eq!(reads.try_recv().unwrap(), "mixed0");
    assert_eq!(reads.try_recv().unwrap(), "mixed1");
    assert!(reads.try_recv().is_err());
    assert!(
        timeout(Duration::from_secs(10), received.recv())
            .await
            .is_err()
    );
    worker.abort();
}

#[tokio::test(start_paused = true)]
async fn verification_window_changes_only_the_encrypted_kind_across_a_retry() {
    let (_dir, initial) = fixture();
    let owner = initial.auth.test_owner().validated();
    let device = Device::subscribe(&initial.auth, &owner, SITE, true);
    let mut endpoint = None;
    for (offset_ms, hit, kind) in [
        (-1, true, "newMail"),
        (0, true, "verificationMail"),
        (1, true, "verificationMail"),
        (1, false, "newMail"),
    ] {
        let service = Notifications::new(initial.auth.clone(), initial.settings.clone());
        service.route(&incoming("same", 1, 0), "current", |_| true);
        let event = service
            .rx
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .try_recv()
            .unwrap();
        let Dispatch::Incoming(mut arrival, targets) = event else {
            unreachable!()
        };
        let display = targets[0].browser.as_ref().unwrap();
        *arrival.candidates.get_mut("same0").unwrap() = display.expires_ms + offset_ms;
        service
            .tx
            .try_send(Dispatch::Incoming(arrival, targets))
            .unwrap();
        // Start beyond the focus window at a fixed fraction of a TTL second.
        advance(Duration::from_millis(750)).await;
        let (sent, mut requests) = mpsc::unbounded_channel();
        let (read, mut reads) = mpsc::unbounded_channel();
        let worker = start(
            &service,
            Arc::new(move |request, _| {
                let (complete, result) = oneshot::channel();
                sent.send((request, complete)).unwrap();
                Box::pin(async move { result.await.unwrap() })
            }),
            Arc::new(move |id| {
                read.send(id).unwrap();
                Box::pin(async move { hit })
            }),
        );
        let mut previous = None;
        for (ttl, result) in [
            (299, Outcome::RateLimited(Some(30))),
            (269, Outcome::Accepted),
        ] {
            let (request, complete) = timeout(Duration::from_secs(35), requests.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(request.url == *endpoint.get_or_insert_with(|| request.url.clone()));
            assert_eq!(request.headers["ttl"], ttl.to_string());
            let data = device.decode(&request).unwrap();
            assert_eq!(data["kind"], kind);
            assert_eq!(data, *previous.get_or_insert_with(|| data.clone()));
            complete.send(result).unwrap();
        }
        assert_eq!(reads.try_recv().unwrap(), "same0");
        assert!(reads.try_recv().is_err());
        assert!(timeout(display::LIFETIME, requests.recv()).await.is_err());
        worker.abort();
    }
}

#[tokio::test(start_paused = true)]
async fn full_reader_pool_and_late_results_produce_one_ordinary_push_per_device() {
    let (_dir, service) = fixture();
    let owner = service.auth.test_owner().validated();
    service
        .settings
        .patch(mailx_core::SettingsPatch {
            notifications: Some(NotificationSettings {
                when_focused: true,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let (read, mut reads) = mpsc::unbounded_channel();
    let (sent, mut requests) = mpsc::unbounded_channel();
    let worker = start(
        &service,
        Arc::new(move |request, _| {
            sent.send(request).unwrap();
            Box::pin(async { Outcome::Accepted })
        }),
        Arc::new(move |id| {
            let (complete, response) = oneshot::channel();
            read.send((id, complete)).unwrap();
            Box::pin(async move { response.await.unwrap() })
        }),
    );
    let mut devices = Vec::new();
    let mut pending = Vec::new();
    let start = Instant::now();
    // Each new subscription can start the next read while older devices wait in FIFO order.
    for index in 0..5 {
        let site = format!("https://device-{index}.example");
        devices.push(Device::subscribe(&service.auth, &owner, &site, true));
        let prefix = format!("batch-{index}-");
        service.route(&incoming(&prefix, 1, 0), "current", |_| true);
        if index < 4 {
            let (id, complete) = timeout(Duration::from_secs(1), reads.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(id, format!("{prefix}0"));
            pending.push(complete);
        }
    }
    let mut seen = HashSet::new();
    for index in 0..15 {
        let request = timeout(Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        let payload = devices
            .iter()
            .find_map(|device| device.decode(&request))
            .unwrap();
        assert_eq!(payload["kind"], "newMail");
        assert!(seen.insert(payload["displayId"].clone()));
        if index == 0 {
            assert!(devices[4].decode(&request).is_some());
            assert!(start.elapsed() < Duration::from_secs(2));
        }
    }
    for late in pending {
        assert!(late.send(true).is_err());
    }
    assert!(reads.try_recv().is_err());
    assert!(
        timeout(Duration::from_secs(5), requests.recv())
            .await
            .is_err()
    );
    worker.abort();
}

#[tokio::test(start_paused = true)]
async fn ending_one_subscription_keeps_six_external_targets_and_the_other_browser_active() {
    use crate::auth::{LocalProof, TEST_OWNER_PASSPHRASE};

    for action in ["logout", "remote", "expiry", "unsubscribe"] {
        let (dir, service) = fixture();
        let auth = &service.auth;
        let owner = auth.test_owner().validated();
        let login = || {
            auth.login_local(
                &owner.owner.email,
                TEST_OWNER_PASSPHRASE,
                None,
                "test",
                None,
            )
            .unwrap()
        };
        let issued = login();
        let departing = issued.validated();
        let other = Device::subscribe(auth, &owner, SITE, false);
        let grant = auth.synthetic_push(&departing, SITE, true);
        create_external_targets(auth);
        let paths = service.route(&incoming(action, 2, 0), "current", |_| true);
        let display = paths.notice(&service, &departing, SITE).unwrap()["displayId"].clone();
        match action {
            "logout" => auth.revoke_session_cookie(&issued.cookie_value).unwrap(),
            "remote" => {
                let proof = LocalProof {
                    password: TEST_OWNER_PASSPHRASE.into(),
                    totp_code: None,
                };
                let sessions = auth
                    .revoke_other_sessions(&owner, &proof, "test", None)
                    .unwrap();
                assert!(sessions.contains(&departing.session_hash));
            }
            "expiry" => {
                let db =
                    rusqlite::Connection::open(dir.path().join("auth/instance.sqlite3")).unwrap();
                assert_eq!(
                    db.execute(
                        "UPDATE sessions SET expires_at=unixepoch()-1 WHERE session_hash=?1",
                        [&departing.session_hash]
                    )
                    .unwrap(),
                    1
                );
            }
            "unsubscribe" => {
                let reference =
                    serde_json::from_value(json!({"id":grant.id,"revision":grant.revision}))
                        .unwrap();
                auth.revoke_web_push(&departing, &reference).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(!service.focus(
            auth,
            serde_json::from_value(display).unwrap(),
            &departing,
            SITE
        ));
        auth.refresh_push_grants().unwrap();
        assert_eq!(
            paths.notice(&service, &departing, SITE).unwrap()["decision"],
            "silent"
        );
        let (tx, mut requests) = mpsc::unbounded_channel();
        let worker = start(
            &service,
            Arc::new(move |request, context| {
                if matches!(context, ResponseContext::WebPush) {
                    let payload = other.decode(&request).unwrap();
                    assert_eq!(payload["kind"], "newMail");
                    assert_eq!(payload["count"], 2);
                }
                tx.send(request.url.host_str().unwrap().to_owned()).unwrap();
                Box::pin(async { Outcome::Accepted })
            }),
            Arc::new(|_| panic!("revoked subscription started a read")),
        );
        let mut hosts = HashSet::new();
        for _ in 0..7 {
            let host = timeout(Duration::from_secs(3), requests.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(hosts.insert(host));
        }
        assert!(hosts.contains("push.example"));
        let mut settings = service.settings.get().unwrap().settings;
        settings.notifications.enabled = false;
        service.settings.update(settings.clone()).unwrap();
        service.settings_changed();
        let off = service.route(&incoming("off", 1, 0), "current", |_| true);
        assert_eq!(
            off.notice(&service, &owner, SITE).unwrap()["decision"],
            "silent"
        );
        settings.notifications.enabled = true;
        service.settings.update(settings).unwrap();
        service.settings_changed();
        let new_session = login().validated();
        assert!(auth.get_web_push(&new_session, SITE).unwrap()["current"].is_null());
        assert!(timeout(display::LIFETIME, requests.recv()).await.is_err());
        worker.abort();
    }
}

#[tokio::test(start_paused = true)]
async fn failed_subscription_deletion_blocks_more_pushes_and_candidate_reads() {
    let (dir, service) = fixture();
    let owner = service.auth.test_owner().validated();
    let grant = service.auth.synthetic_push(&owner, SITE, true);
    let db = rusqlite::Connection::open(dir.path().join("auth/instance.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER fail BEFORE DELETE ON web_push_subscriptions BEGIN SELECT RAISE(ABORT,'test'); END").unwrap();
    let (tx, mut sent) = mpsc::unbounded_channel();
    let worker = start(
        &service,
        Arc::new(move |_, _| {
            tx.send(()).unwrap();
            Box::pin(async { Outcome::Suspend("expired") })
        }),
        Arc::new(|_| panic!("must not read for a rejected subscription")),
    );
    assert_eq!(
        service.test_push(grant.clone(), owner.clone()).await,
        "expired"
    );
    assert_eq!(sent.try_recv(), Ok(()));
    assert_eq!(service.auth.push_grants().unwrap().len(), 1);
    service.route(&incoming("after", 1, 0), "current", |_| true);
    assert_eq!(service.test_push(grant, owner).await, "cancelled");
    assert!(sent.try_recv().is_err());
    worker.abort();
}

#[tokio::test]
async fn filtered_batches_do_not_exhaust_display_slots() {
    let (_dir, service) = fixture();
    let owner = service.auth.test_owner().validated();
    service.auth.synthetic_push(&owner, SITE, false);
    service
        .settings
        .patch(mailx_core::SettingsPatch {
            notifications: Some(NotificationSettings {
                muted_senders: vec!["skip0@example.test".into()],
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let (tx, mut sent) = mpsc::unbounded_channel();
    let worker = start(
        &service,
        Arc::new(move |_, _| {
            tx.send(()).unwrap();
            Box::pin(async { Outcome::Accepted })
        }),
        Arc::new(|_| panic!("unexpected read")),
    );
    let filtered = incoming("skip", 1, 0);
    for _ in 0..520 {
        let routes = service.route(&filtered, "current", |_| true);
        assert_eq!(
            routes.notice(&service, &owner, SITE).unwrap()["decision"],
            "push"
        );
        tokio::task::yield_now().await;
    }
    service.route(&incoming("allowed", 1, 0), "current", |_| true);
    timeout(Duration::from_secs(3), sent.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(sent.try_recv().is_err());
    worker.abort();
}
