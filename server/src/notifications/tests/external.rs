use super::*;
use crate::auth::{
    LocalProof, TEST_OWNER_PASSPHRASE,
    notifications::{Action, TargetRef},
};
use channels::{Outcome, ResponseContext};
use mailbox::Mailbox;
use scheduling::{Receiver, Request, fixture};

pub(super) struct Setup {
    pub service: Arc<Notifications>,
    pub owner: ValidatedSession,
    pub mailbox: Mailbox,
    _dir: tempfile::TempDir,
}

impl Setup {
    pub fn new() -> Self {
        let (dir, service) = fixture();
        let owner = service.auth.test_owner().validated();
        Self {
            service,
            owner,
            mailbox: Mailbox::new(),
            _dir: dir,
        }
    }

    pub fn save(&self, mut destination: Value, previous: Option<&TargetRef>) -> TargetRef {
        for (key, value) in destination.as_object_mut().unwrap() {
            if key != "kind" {
                *value = json!({"action":"replace", "value":value});
            }
        }
        let mut request = json!({
            "name":"Receiver", "proof":{"password":TEST_OWNER_PASSPHRASE},
            "sources":[self.mailbox.source], "confirmHttp":false,
            "destination":destination, "template":{"title":"Mail", "text":"{{count}} new"}
        });
        if let Some(old) = previous {
            request["id"] = json!(old.id);
            request["revision"] = json!(old.revision);
        }
        let saved = self
            .service
            .auth
            .save_notification_target(
                &self.owner,
                "test",
                &self.mailbox.core,
                serde_json::from_value(request).unwrap(),
            )
            .unwrap();
        let mut target: TargetRef = serde_json::from_value(saved).unwrap();
        target.proof = Some(LocalProof {
            password: TEST_OWNER_PASSPHRASE.into(),
            totp_code: None,
        });
        self.change(&mut target, Action::Enable);
        target
    }

    fn change(&self, target: &mut TargetRef, action: Action) {
        let changed = self
            .service
            .auth
            .change_notification_target(
                &self.owner,
                "test",
                Some(&self.mailbox.core),
                action,
                target,
            )
            .unwrap();
        target.revision = changed["revision"].as_u64().unwrap() as u32;
    }

    fn send(&self, ids: &[&str]) {
        let mail = NewMail {
            account_id: self.mailbox.source.account_id.clone(),
            account_name: "Private".into(),
            count: ids.len() as u32,
            messages: ids.iter().map(|id| message(id, true)).collect(),
        };
        self.service
            .route(&mail, &self.mailbox.source.mailbox_source_id, |_| true);
    }

    fn view(&self, target: &TargetRef) -> Value {
        let mut rows = self.service.auth.notification_targets(&self.owner).unwrap();
        self.service.include_status(&mut rows);
        rows.into_iter().find(|row| row["id"] == target.id).unwrap()
    }
}

impl Request {
    fn channel_text(&self) -> (usize, &Value) {
        match self.context {
            ResponseContext::Webhook => (0, &self.body["text"]),
            ResponseContext::Feishu => (1, &self.body["content"]["text"]),
            ResponseContext::Bark => (2, &self.body["body"]),
            ResponseContext::Ntfy(_) => (3, &self.body["message"]),
            ResponseContext::Telegram(_) => (4, &self.body["text"]),
            ResponseContext::Wecom => (5, &self.body["text"]["content"]),
            ResponseContext::WebPush => unreachable!(),
        }
    }

    fn respond(self, status: u16, body: Value, expected: Outcome) {
        let outcome = self.context.classify(
            http::StatusCode::from_u16(status).unwrap(),
            &serde_json::to_vec(&body).unwrap(),
            None,
        );
        assert_eq!(outcome, expected);
        self.reply.send(outcome).unwrap();
    }
}

async fn deliver_batch(setup: &Setup, receiver: &mut Receiver, ids: &[&str], expected: [usize; 6]) {
    setup.send(ids);
    let mut counts = [0; 6];
    let mut retry = None;
    let mut earliest = None;
    let step = ids[0];
    for _ in 0..expected.iter().sum() {
        let request = receiver.next().await;
        let (index, text) = request.channel_text();
        counts[index] += 1;
        let content = if step == "A" { "2 new" } else { "1 new" };
        assert!(text.as_str().unwrap().ends_with(content));
        assert!(!request.body.to_string().contains("Private"));
        if counts[index] == 2 {
            let first: Value = retry.take().unwrap();
            assert!(Instant::now() >= earliest.take().unwrap());
            if matches!(request.context, ResponseContext::Feishu) {
                assert!(first["timestamp"] != request.body["timestamp"]);
                assert!(first["sign"] != request.body["sign"]);
                assert_eq!(first["content"], request.body["content"]);
                // Feishu signs wall seconds. Control the remaining monotonic waits.
                tokio::time::pause();
            } else {
                assert!(first == request.body);
            }
        }
        match (step, request.host.as_str(), counts[index]) {
            ("A", "open.feishu.cn", 1) => {
                retry = Some(request.body.clone());
                earliest = Some(Instant::now() + Duration::from_secs(1));
                request.respond(200, json!({"code":11232}), Outcome::RateLimited(None));
            }
            ("D", "open.feishu.cn", _) => request.respond(
                200,
                json!({"code":19024}),
                Outcome::Rejected("feishuKeyword"),
            ),
            ("G", "ntfy.example.test", 1) => {
                retry = Some(request.body.clone());
                earliest = Some(Instant::now() + Duration::from_secs(1));
                request.respond(429, json!({}), Outcome::RateLimited(None));
            }
            ("I", "api.telegram.org", 1) => {
                retry = Some(request.body.clone());
                earliest = Some(Instant::now() + Duration::from_secs(4));
                request.respond(
                    429,
                    json!({"ok":false,"error_code":429,"parameters":{"retry_after":4}}),
                    Outcome::RateLimited(Some(4)),
                );
            }
            ("I", "qyapi.weixin.qq.com", _) => request.respond(
                200,
                json!({"errcode":93004}),
                Outcome::Suspend("wecomDisabled"),
            ),
            ("J", "api.telegram.org", _) => request.respond(
                400,
                json!({"ok":false,"error_code":400,"parameters":{"migrate_to_chat_id":-2048}}),
                Outcome::Suspend("telegramMigration"),
            ),
            (_, "open.feishu.cn", _) => request.respond(200, json!({"code":0}), Outcome::Accepted),
            _ => {
                let outcome = external_receipt(&request.host, request.context);
                assert_eq!(outcome, Outcome::Accepted);
                request.reply.send(outcome).unwrap();
            }
        }
    }
    assert_eq!(counts, expected);
    assert!(retry.is_none());
    receiver.quiet(Duration::from_secs(2)).await;
}

#[tokio::test]
async fn six_channels_handle_overlap_limits_disable_resume_and_migration_independently() {
    let setup = Setup::new();
    let [feishu, bark, wecom, telegram, ntfy] = external_destinations();
    let _hook = setup.save(
        json!({"kind":"webhook","url":"https://example.test/hook","token":"sample"}),
        None,
    );
    let mut feishu = setup.save(feishu, None);
    let mut bark = setup.save(bark, None);
    let mut ntfy = setup.save(ntfy, None);
    let mut telegram = setup.save(telegram, None);
    let mut wecom = setup.save(wecom, None);
    let mut rx = Receiver::start(&setup.service);
    deliver_batch(&setup, &mut rx, &["A", "B"], [1, 2, 1, 1, 1, 1]).await;
    deliver_batch(&setup, &mut rx, &["B", "C"], [1; 6]).await;
    deliver_batch(&setup, &mut rx, &["D"], [1; 6]).await;
    assert_eq!(setup.view(&feishu)["lastResult"], "feishuKeyword");
    setup.change(&mut feishu, Action::Disable);
    deliver_batch(&setup, &mut rx, &["E"], [1, 0, 1, 1, 1, 1]).await;
    setup.change(&mut feishu, Action::Enable);
    setup.change(&mut bark, Action::Disable);
    deliver_batch(&setup, &mut rx, &["F"], [1, 1, 0, 1, 1, 1]).await;
    setup.change(&mut bark, Action::Enable);
    deliver_batch(&setup, &mut rx, &["G"], [1, 1, 1, 2, 1, 1]).await;
    setup.change(&mut ntfy, Action::Disable);
    deliver_batch(&setup, &mut rx, &["H"], [1, 1, 1, 0, 1, 1]).await;
    setup.change(&mut ntfy, Action::Enable);
    deliver_batch(&setup, &mut rx, &["I"], [1, 1, 1, 1, 2, 1]).await;
    assert_eq!(setup.view(&wecom)["pauseReason"], "wecomDisabled");
    deliver_batch(&setup, &mut rx, &["J"], [1, 1, 1, 1, 1, 0]).await;
    assert_eq!(setup.view(&telegram)["pauseReason"], "telegramMigration");
    for target in [&mut wecom, &mut telegram] {
        target.revision += 1;
        setup.change(target, Action::Reconfirm);
        assert_eq!(setup.view(target)["state"], "disabled");
        setup.change(target, Action::Enable);
    }
    assert_eq!(setup.service.auth.notification_grants().unwrap().len(), 6);
    let toggle = |enabled| {
        let snapshot = setup
            .service
            .settings
            .patch(mailx_core::SettingsPatch {
                notifications: Some(NotificationSettings {
                    enabled,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        setup.service.settings_changed(&snapshot);
    };
    toggle(false);
    deliver_batch(&setup, &mut rx, &["K"], [0; 6]).await;
    toggle(true);
    rx.quiet(display::LIFETIME).await;
}

#[tokio::test(start_paused = true)]
async fn swapped_receipts_are_unknown_and_late_results_belong_to_the_original_target_version() {
    let setup = Setup::new();
    let telegram = |chat| json!({"kind":"telegram", "token":"123:synthetic", "chatId":chat});
    let ntfy = |topic| json!({"kind":"ntfy", "url":"https://ntfy.example.test", "topic":topic, "token":"sample"});
    let work = setup.save(telegram("-1024"), None);
    let home = setup.save(telegram("-2048"), None);
    let first = setup.save(ntfy("first"), None);
    let second = setup.save(ntfy("second"), None);
    let mut rx = Receiver::start(&setup.service);
    let receive_all = async |rx: &mut Receiver| {
        let mut requests = Vec::new();
        for _ in 0..4 {
            requests.push(rx.next().await);
        }
        requests
    };
    setup.send(&["parallel"]);
    for request in receive_all(&mut rx).await {
        let swapped = match request.context {
            ResponseContext::Telegram(_) => {
                let chat = if request.body["chat_id"] == -1024 {
                    -2048
                } else {
                    -1024
                };
                json!({"ok":true,"result":{"message_id":7,"chat":{"id":chat}}})
            }
            ResponseContext::Ntfy(_) => {
                let topic = if request.body["topic"] == "first" {
                    "second"
                } else {
                    "first"
                };
                json!({"id":"7","event":"message","topic":topic})
            }
            _ => unreachable!(),
        };
        request.respond(200, swapped, Outcome::Unknown);
    }
    rx.quiet(Duration::from_secs(10)).await;
    for target in [&work, &home, &first, &second] {
        assert_eq!(setup.view(target)["lastResult"], "unknown");
    }

    setup.send(&["delayed"]);
    let pending = receive_all(&mut rx).await;
    let new_work = setup.save(telegram("-3072"), Some(&work));
    let new_first = setup.save(ntfy("third"), Some(&first));
    for request in pending {
        let body = match request.context {
            ResponseContext::Telegram(_) => {
                json!({"ok":true,"result":{"message_id":9,"chat":{"id":request.body["chat_id"]}}})
            }
            ResponseContext::Ntfy(_) => {
                json!({"id":"9","event":"message","topic":request.body["topic"]})
            }
            _ => unreachable!(),
        };
        request.respond(200, body, Outcome::Accepted);
    }
    rx.quiet(display::LIFETIME).await;
    for (target, kind, origin) in [
        (&new_work, "telegram", "https://api.telegram.org"),
        (&new_first, "ntfy", "https://ntfy.example.test"),
    ] {
        let summary = setup.view(target);
        assert_eq!(summary["state"], "enabled");
        assert!(summary["lastResult"].is_null());
        assert!(summary["destination"] == json!({"kind":kind,"origin":origin,"tokenSet":true}));
    }
    for target in [&home, &second] {
        assert_eq!(setup.view(target)["lastResult"], "accepted");
    }
}

#[tokio::test(start_paused = true)]
async fn changing_recipients_or_credentials_and_resetting_owner_cancel_backoff() {
    let setup = Setup::new();
    let [feishu, bark, wecom, telegram, ntfy] = external_destinations();
    let cases = [
        (
            feishu.clone(),
            "url",
            "https://open.feishu.cn/open-apis/bot/v2/hook/new",
        ),
        (feishu, "signingKey", "new-key"),
        (bark, "deviceKey", "new-device"),
        (
            wecom,
            "url",
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=other",
        ),
        (telegram.clone(), "chatId", "-3072"),
        (telegram, "token", "123:rotated"),
        (ntfy.clone(), "url", "https://new.example.test"),
        (ntfy.clone(), "topic", "other"),
        (ntfy, "token", "rotated"),
    ];
    let mut rx = Receiver::start(&setup.service);
    for (mut destination, field, replacement) in cases {
        let previous = setup.save(destination.clone(), None);
        setup.send(&["pending"]);
        rx.next()
            .await
            .reply
            .send(Outcome::RateLimited(Some(8)))
            .unwrap();
        rx.quiet(Duration::from_secs(1)).await;
        destination[field] = json!(replacement);
        let mut changed = setup.save(destination, Some(&previous));
        rx.quiet(Duration::from_secs(10)).await;
        assert!(setup.view(&changed)["lastResult"].is_null());
        setup.send(&["next"]);
        rx.next().await.reply.send(Outcome::Accepted).unwrap();
        setup.change(&mut changed, Action::Disable);
    }
    let [feishu, ..] = external_destinations();
    let target = setup.save(feishu, None);
    setup.send(&["reset"]);
    rx.next().await.reply.send(Outcome::NotSent).unwrap();
    rx.quiet(Duration::from_millis(300)).await;
    setup
        .service
        .auth
        .reset_owner("owner@example.test", "MailX")
        .unwrap();
    assert!(
        setup
            .service
            .auth
            .with_delivery(
                &target.id,
                target.revision,
                None,
                Some(&setup.mailbox.source),
                |_| ()
            )
            .is_err()
    );
    setup.send(&["after-reset"]);
    rx.quiet(display::LIFETIME).await;
}

#[tokio::test]
async fn oversized_legacy_push_is_paused_but_can_be_shortened_without_reentering_secrets() {
    for (kind, url, text, fields) in [
        (
            "bark",
            "https://api.day.app",
            "x".repeat(4096),
            json!({"deviceKey":"device-example"}),
        ),
        (
            "ntfy",
            "http://ntfy.test",
            "\"".repeat(4096),
            json!({"topic":"hidden-topic", "token":"publish-example"}),
        ),
    ] {
        let setup = Setup::new();
        let auth = &setup.service.auth;
        let save = |request: Value| {
            auth.save_notification_target(
                &setup.owner,
                "test",
                &setup.mailbox.core,
                serde_json::from_value(request).unwrap(),
            )
        };
        let mut destination = fields.clone();
        destination["url"] = json!(url);
        for value in destination.as_object_mut().unwrap().values_mut() {
            *value = json!({"action":"replace","value":value});
        }
        destination["kind"] = json!(kind);
        let mut request = json!({
            "name":"Receiver", "proof":{"password":TEST_OWNER_PASSPHRASE},
            "sources":[setup.mailbox.source], "confirmHttp":url.starts_with("http:"),
            "destination":destination, "template":{"title":"MailX","text":"short"}
        });
        let mut target: TargetRef = serde_json::from_value(save(request.clone()).unwrap()).unwrap();
        target.proof = Some(LocalProof {
            password: TEST_OWNER_PASSPHRASE.into(),
            totp_code: None,
        });
        setup.change(&mut target, Action::Enable);
        auth.install_legacy_template(&target.id, text.clone());
        assert!(
            auth.with_delivery(
                &target.id,
                target.revision,
                None,
                Some(&setup.mailbox.source),
                |_| panic!("oversized")
            )
            .is_err()
        );
        for _ in 0..2 {
            auth.prepare_notifications(mailx_core::NotificationRecovery::Intact)
                .unwrap();
            assert!(auth.notification_grants().unwrap().is_empty());
        }
        let row = setup.view(&target);
        assert_eq!(row["state"], "paused");
        assert_eq!(row["pauseReason"], "payloadTooLarge");
        assert!(row["template"]["text"] == text);
        assert_eq!(row["destination"]["origin"], url);
        for secret in fields.as_object().unwrap().values() {
            assert!(!row.to_string().contains(secret.as_str().unwrap()));
        }
        request["id"] = json!(target.id);
        request["revision"] = row["revision"].clone();
        for (key, value) in request["destination"].as_object_mut().unwrap() {
            if key != "kind" {
                *value = json!({"action":"keep"});
            }
        }
        let saved = save(request).unwrap();
        target.revision = saved["revision"].as_u64().unwrap() as u32;
        assert_eq!(setup.view(&target)["state"], "paused");
        setup.change(&mut target, Action::Reconfirm);
        setup.change(&mut target, Action::Enable);
        assert_eq!(setup.view(&target)["template"]["text"], "short");
        assert_eq!(auth.notification_grants().unwrap().len(), 1);
    }
}
