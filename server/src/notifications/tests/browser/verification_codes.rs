use super::*;
use crate::notifications::tests::external::Setup;
use tokio::time::timeout;

const CODE: &str = "001234";

fn subscribe(setup: &Setup, origin: &str, mode: VerificationMode) -> Device {
    let (device, subscription) = Device::material();
    setup.service.auth.synthetic_browser_mode(
        &setup.owner,
        origin,
        mode,
        subscription,
        &setup.mailbox.source,
    );
    device
}

fn route(setup: &Setup, count: usize) -> Routes {
    let mut mail = setup.mailbox.arrival();
    mail.messages.truncate(count);
    mail.count = count as u32;
    setup
        .service
        .route(&mail, &setup.mailbox.source.mailbox_source_id, |_| true)
}

fn run(setup: &Setup, transport: scheduler::Transport) -> tokio::task::JoinHandle<()> {
    let core = setup.mailbox.core.clone();
    tokio::spawn(scheduler::run(
        setup.service.clone(),
        Box::new(move |source, ids| recheck(&core, source, ids)),
        setup.service.rx.lock().unwrap().take().unwrap(),
        fixed(transport),
        Arc::new(setup.mailbox.core.clone()),
    ))
}

#[tokio::test]
async fn only_the_authorized_browser_gets_the_code_for_a_single_message() {
    let setup = Setup::new();
    setup.mailbox.set_mime(0, "Your verification code: 001234");
    setup.save(
        json!({"kind":"webhook", "url":"https://example.test/hook", "token":"sample"}),
        None,
    );
    let devices = [
        (SITE, subscribe(&setup, SITE, VerificationMode::Code)),
        (OTHER, subscribe(&setup, OTHER, VerificationMode::Hint)),
        (
            "https://private.example",
            subscribe(&setup, "https://private.example", VerificationMode::Off),
        ),
    ];
    let (tx, mut rx) = mpsc::unbounded_channel();
    let worker = run(
        &setup,
        Arc::new(move |request, context| {
            tx.send((request, context)).unwrap();
            Box::pin(async { Outcome::Accepted })
        }),
    );
    let paths = route(&setup, 1);
    let mut recipients = std::collections::HashSet::new();
    for _ in 0..4 {
        let (request, context) = timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        if !matches!(context, ResponseContext::WebPush) {
            assert!(recipients.insert("webhook"));
            let body = std::str::from_utf8(&request.body).unwrap();
            assert!(!body.contains(CODE) && !body.contains("verification"));
            continue;
        }
        let (site, notice) = devices
            .iter()
            .find_map(|(site, device)| device.decode(&request).map(|notice| (*site, notice)))
            .unwrap();
        assert!(recipients.insert(site));
        let sse = paths.notice(&setup.service, &setup.owner, site).unwrap();
        assert_eq!(
            sse,
            json!({"version":1,"decision":"push","displayId":notice["displayId"]})
        );
        assert_eq!(notice["count"], 1);
        match site {
            SITE => {
                assert_eq!(notice["kind"], "verificationCode");
                assert!(notice["code"] == CODE);
                let remaining =
                    notice["expiresAt"].as_i64().unwrap() - Utc::now().timestamp_millis();
                assert!((1..=300_000).contains(&remaining));
            }
            OTHER => assert_eq!(notice["kind"], "verificationMail"),
            _ => assert_eq!(notice["kind"], "newMail"),
        }
        assert_eq!(notice.get("code").is_some(), site == SITE);
    }
    worker.abort();
}

#[tokio::test]
async fn ambiguous_mail_stays_ordinary_and_summaries_never_include_codes() {
    for (content, count, read_second, kind) in [
        (
            "Your verification code: 001234, 654321",
            1,
            false,
            "newMail",
        ),
        (
            "Your verification code: 001234",
            2,
            false,
            "verificationMail",
        ),
        (
            "Your verification code: 001234",
            2,
            true,
            "verificationMail",
        ),
    ] {
        let setup = Setup::new();
        setup.mailbox.set_mime(0, content);
        setup.mailbox.set_mime(1, "No candidate here");
        let device = subscribe(&setup, SITE, VerificationMode::Code);
        route(&setup, count);
        if read_second {
            setup
                .mailbox
                .core
                .mail_flags(
                    &setup.mailbox.ids[1..],
                    Some(true),
                    None,
                    mailx_core::MailChangeSource::User,
                )
                .unwrap();
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        let worker = run(
            &setup,
            Arc::new(move |request, _| {
                tx.send(request).unwrap();
                Box::pin(async { Outcome::Accepted })
            }),
        );
        let request = timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let notice = device.decode(&request).unwrap();
        assert_eq!(notice["kind"], kind);
        assert_eq!(notice["count"], count - usize::from(read_second));
        assert_eq!(notice["version"], 1);
        assert!(notice.get("code").is_none());
        worker.abort();
    }
}

#[tokio::test]
async fn retries_require_the_original_result_even_when_a_new_body_has_the_same_code() {
    for replace in [false, true] {
        let setup = Setup::new();
        setup.mailbox.set_mime(0, "Your verification code: 001234");
        let device = subscribe(&setup, SITE, VerificationMode::Code);
        let grant = setup.service.auth.push_grants().unwrap()[0].clone();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (finish, wait) = oneshot::channel();
        let wait = Mutex::new(Some(wait));
        let worker = run(
            &setup,
            Arc::new(move |request, _| {
                let notice = device.decode(&request).unwrap();
                if notice["kind"] != "test" {
                    tx.send(notice).unwrap();
                }
                let first = wait.lock().unwrap().take();
                Box::pin(async move {
                    if let Some(first) = first {
                        first.await.unwrap();
                        Outcome::NotSent
                    } else {
                        Outcome::Accepted
                    }
                })
            }),
        );
        route(&setup, 1);
        let initial = timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(initial["kind"], "verificationCode");
        let display_id = serde_json::from_value(initial["displayId"].clone()).unwrap();
        assert!(
            matches!(preparation(&setup, display_id), Some(CopyPreparation::Pending { expires_at }) if expires_at == initial["expiresAt"])
        );
        if replace {
            setup
                .mailbox
                .set_mime(0, "Your verification code: 001234. New message.");
            let next = setup
                .mailbox
                .core
                .notification_verification_code(setup.mailbox.ids[0].clone())
                .await
                .unwrap()
                .unwrap();
            assert!(next.code == CODE);
            assert!(preparation(&setup, display_id).is_none());
        }
        finish.send(()).unwrap();
        // The probe goes through the same FIFO after the automatic retry settles.
        assert_eq!(
            setup.service.test_push(grant, setup.owner.clone()).await,
            "accepted"
        );
        if !replace {
            assert!(rx.try_recv().unwrap() == initial);
        }
        assert_eq!(prepare(&setup, display_id).is_some(), !replace);
        assert!(rx.try_recv().is_err());
        worker.abort();
    }
}

/// A second command through the FIFO ensures the display has reached its
/// terminal state before the workbench attempts to resolve the action.
async fn delivered(setup: &Setup, mode: VerificationMode, outcome: Outcome) -> Uuid {
    setup.mailbox.set_mime(0, "Your verification code: 001234");
    let device = subscribe(setup, SITE, mode);
    let grant = setup.service.auth.push_grants().unwrap()[0].clone();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (finish, wait) = oneshot::channel();
    let wait = Mutex::new(Some(wait));
    let worker = run(
        setup,
        Arc::new(move |request, _| {
            let data = device.decode(&request).unwrap();
            let result = if data["kind"] == "test" {
                Outcome::Accepted
            } else {
                assert_eq!(
                    data["kind"] == "verificationCode",
                    mode == VerificationMode::Code
                );
                tx.send(serde_json::from_value(data["displayId"].clone()).unwrap())
                    .unwrap();
                outcome
            };
            let first = wait.lock().unwrap().take();
            Box::pin(async move {
                if let Some(first) = first {
                    first.await.unwrap();
                }
                result
            })
        }),
    );
    route(setup, 1);
    let id = timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    if mode == VerificationMode::Code {
        assert!(matches!(
            preparation(setup, id),
            Some(CopyPreparation::Pending { .. })
        ));
        let recognition = setup
            .mailbox
            .core
            .cached_verification_code_status(&setup.mailbox.ids[0])
            .unwrap()
            .recognition_id
            .unwrap();
        assert!(consume(setup, id, recognition.parse().unwrap()).is_none());
        assert!(
            setup
                .service
                .prepare_copy(
                    &setup.service.auth,
                    &setup.mailbox.core,
                    id,
                    &setup.owner,
                    OTHER
                )
                .is_none()
        );
    } else {
        assert!(preparation(setup, id).is_none());
    }
    finish.send(()).unwrap();
    assert_eq!(
        setup.service.test_push(grant, setup.owner.clone()).await,
        "accepted"
    );
    worker.abort();
    id
}

fn prepare(setup: &Setup, id: Uuid) -> Option<(String, String)> {
    match preparation(setup, id)? {
        CopyPreparation::Ready { email, recognition } => Some((email, recognition.to_string())),
        CopyPreparation::Pending { .. } => panic!("unexpected pending receipt"),
    }
}

fn preparation(setup: &Setup, id: Uuid) -> Option<CopyPreparation> {
    setup.service.prepare_copy(
        &setup.service.auth,
        &setup.mailbox.core,
        id,
        &setup.owner,
        SITE,
    )
}

fn consume(setup: &Setup, id: Uuid, recognition: Uuid) -> Option<String> {
    setup.service.consume_copy(
        &setup.service.auth,
        &setup.mailbox.core,
        id,
        &setup.owner,
        SITE,
        recognition,
    )
}

#[tokio::test]
async fn copy_rechecks_the_session_and_consumes_once_without_removing_the_click_target() {
    let setup = Setup::new();
    let id = delivered(&setup, VerificationMode::Code, Outcome::Accepted).await;
    let Setup {
        service,
        mailbox,
        owner,
        ..
    } = &setup;
    let (email, token) = prepare(&setup, id).unwrap();
    let recognition = Uuid::parse_str(&token).unwrap();
    assert_eq!(email, mailbox.ids[0]);
    assert!(
        mailbox
            .core
            .cached_verification_code_status(&email)
            .unwrap()
            .recognition_id
            .as_ref()
            == Some(&token)
    );
    let other = service
        .auth
        .login_local(
            &owner.owner.email,
            crate::auth::TEST_OWNER_PASSPHRASE,
            None,
            "test",
            None,
        )
        .unwrap()
        .validated();
    for (session, origin) in [(&other, SITE), (owner, OTHER)] {
        assert!(
            service
                .prepare_copy(&service.auth, &mailbox.core, id, session, origin)
                .is_none()
        );
        assert!(
            service
                .consume_copy(
                    &service.auth,
                    &mailbox.core,
                    id,
                    session,
                    origin,
                    recognition
                )
                .is_none()
        );
    }
    assert!(consume(&setup, id, Uuid::new_v4()).is_none());
    // A failed clipboard write never sends the confirmation. Retrying the
    // preparation must yield the original recognition, with no mail changes.
    assert!(prepare(&setup, id).unwrap().1 == token);
    let barrier = std::sync::Barrier::new(2);
    let copy = || {
        barrier.wait();
        consume(&setup, id, recognition)
    };
    let mut outcomes = std::thread::scope(|scope| {
        let a = scope.spawn(copy);
        let b = scope.spawn(copy);
        [a.join().unwrap(), b.join().unwrap()]
    });
    outcomes.sort();
    assert_eq!(outcomes, [None, Some(email.clone())]);
    assert!(prepare(&setup, id).is_none());
    assert!(consume(&setup, id, recognition).is_none());
    assert_eq!(
        service.click(&service.auth, &mailbox.core, id, owner, SITE),
        Some((mailbox.source.account_id.clone(), email))
    );
}

#[tokio::test]
async fn failed_deliveries_and_classification_only_notices_do_not_grant_copy() {
    for (mode, outcome) in [
        (VerificationMode::Hint, Outcome::Accepted),
        (VerificationMode::Off, Outcome::Accepted),
        (VerificationMode::Code, Outcome::Rejected("payload")),
    ] {
        let setup = Setup::new();
        let id = delivered(&setup, mode, outcome).await;
        assert!(prepare(&setup, id).is_none());
    }
}

#[tokio::test]
async fn copy_preparation_and_confirmation_expire_with_the_original_display() {
    let setup = Setup::new();
    let id = delivered(&setup, VerificationMode::Code, Outcome::Unknown).await;
    let recognition = Uuid::parse_str(&prepare(&setup, id).unwrap().1).unwrap();
    tokio::time::pause();
    tokio::time::advance(display::LIFETIME).await;
    assert!(prepare(&setup, id).is_none());
    assert!(consume(&setup, id, recognition).is_none());
}

#[tokio::test]
async fn confirmation_requires_an_unchanged_message_policy_and_grant() {
    for change in ["revoked", "hidden", "invalidated", "read", "newBody"] {
        let setup = Setup::new();
        let id = delivered(&setup, VerificationMode::Code, Outcome::Accepted).await;
        let recognition = Uuid::parse_str(&prepare(&setup, id).unwrap().1).unwrap();
        let Setup {
            service, mailbox, ..
        } = &setup;
        match change {
            "revoked" => service.auth.revoke_push_hints().unwrap(),
            "hidden" => {
                service
                    .settings
                    .patch(mailx_core::SettingsPatch {
                        notifications: Some(NotificationSettings {
                            show_preview: false,
                            ..Default::default()
                        }),
                        ..Default::default()
                    })
                    .unwrap();
            }
            "invalidated" => service.invalidate(&mailbox.source.account_id),
            "read" => {
                mailbox
                    .core
                    .mail_flags(
                        &mailbox.ids[..1],
                        Some(true),
                        None,
                        mailx_core::MailChangeSource::User,
                    )
                    .unwrap();
            }
            "newBody" => {
                mailbox.set_mime(0, "Your verification code: 001234. Body changed.");
                assert!(
                    mailbox
                        .core
                        .notification_verification_code(mailbox.ids[0].clone())
                        .await
                        .unwrap()
                        .is_some()
                );
            }
            _ => unreachable!(),
        }
        assert!(consume(&setup, id, recognition).is_none(), "{change}");
        assert!(prepare(&setup, id).is_none(), "{change}");
    }
}
