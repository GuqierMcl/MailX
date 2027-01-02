use super::*;
use crate::notifications::tests::{external::Setup, mailbox::Mailbox, scheduling::fixture};
use mailx_core::{MailChangeSource, SettingsPatch};

#[tokio::test]
async fn count_claim_uses_unread_inbox_after_a_pending_move() {
    let (_dir, service) = fixture();
    let auth = &service.auth;
    let owner = auth.test_owner().validated();
    let mailbox = Mailbox::new();
    Device::subscribe_for(auth, &owner, SITE, true, &mailbox.source);
    let mail = mailbox.arrival();
    let permits = service.tx.try_reserve_many(INPUT_CAPACITY).unwrap();
    let routes = service.route(&mail, &mailbox.source.mailbox_source_id, |_| true);
    drop(permits);
    let notice = routes.notice(&service, &owner, SITE).unwrap();
    assert_eq!(notice["decision"], "countOnly");
    let id = serde_json::from_value(notice["displayId"].clone()).unwrap();
    let moved = mailbox
        .core
        .move_emails(&mailbox.ids[..1], "other", false)
        .unwrap();
    assert!(moved.undoable);
    service.wait_for_focus(id, &owner, SITE).await;
    let claim = || service.claim(auth, &mailbox.core, id, &owner, SITE);
    assert_eq!(claim(), Some(1));
    mailbox.core.undo_move(&moved.batch_id).unwrap();
    assert_eq!(claim(), None);
}

#[tokio::test]
async fn synced_rules_invalidate_a_pending_count_claim() {
    let (_dir, service) = fixture();
    let auth = &service.auth;
    let owner = auth.test_owner().validated();
    let mailbox = Mailbox::new();
    Device::subscribe_for(auth, &owner, SITE, true, &mailbox.source);
    let _permits = service.tx.try_reserve_many(INPUT_CAPACITY).unwrap();
    let routes = service.route(
        &mailbox.arrival(),
        &mailbox.source.mailbox_source_id,
        |_| true,
    );
    let notice = routes.notice(&service, &owner, SITE).unwrap();
    assert_eq!(notice["decision"], "countOnly");
    let id = serde_json::from_value(notice["displayId"].clone()).unwrap();
    service.invalidate("");
    service.wait_for_focus(id, &owner, SITE).await;
    assert_eq!(service.claim(auth, &mailbox.core, id, &owner, SITE), None);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    MoveFirst,
    UndoFirst,
    MoveBoth,
    RetryAfterMove,
    RulesBeforeSend,
    RulesBeforeRetry,
    MoveAfterHit,
    ReadAfterHit,
    ArchiveAfterHit,
    BlockAfterHit,
    MuteAndUnmute,
    HidePreview,
    BadgeOnly,
}

#[tokio::test]
async fn pending_moves_and_undo_are_rechecked_for_webhook_and_push() {
    for change in [
        Change::MoveFirst,
        Change::UndoFirst,
        Change::MoveBoth,
        Change::RetryAfterMove,
    ] {
        check_delivery(change, true).await;
    }
}

#[tokio::test]
async fn push_rechecks_the_hit_and_delivery_set_after_recognition() {
    for change in [
        Change::MoveAfterHit,
        Change::ReadAfterHit,
        Change::ArchiveAfterHit,
        Change::BlockAfterHit,
        Change::HidePreview,
    ] {
        check_delivery(change, false).await;
    }
}

#[tokio::test]
async fn settings_commits_are_seen_before_callbacks_and_skipped_revisions_fail_closed() {
    for change in [
        Change::MuteAndUnmute,
        Change::BadgeOnly,
        Change::RulesBeforeSend,
        Change::RulesBeforeRetry,
    ] {
        check_delivery(change, true).await;
    }
}

async fn check_delivery(change: Change, external: bool) {
    let setup = Setup::new();
    let Setup {
        service,
        owner,
        mailbox,
        ..
    } = &setup;
    let auth = &service.auth;
    let target = external.then(|| {
        setup.save(
            json!({
                "kind":"webhook", "url":"https://example.test/hook", "token":"sample"
            }),
            None,
        )
    });
    let browser = Device::subscribe_for(auth, owner, SITE, true, &mailbox.source);
    let grant = auth.push_grants().unwrap()[0].clone();
    let mail = mailbox.arrival();
    let paths = service.route(&mail, &mailbox.source.mailbox_source_id, |_| true);
    assert_eq!(
        paths.notice(service, owner, SITE).unwrap()["decision"],
        "push"
    );
    let first = &mailbox.ids[..1];
    let mut pending = None;
    match change {
        Change::MoveFirst | Change::UndoFirst => {
            let moved = mailbox.core.move_emails(first, "other", false).unwrap();
            if change == Change::UndoFirst {
                mailbox.core.undo_move(&moved.batch_id).unwrap();
            }
        }
        Change::MoveBoth => {
            pending = Some(
                mailbox
                    .core
                    .move_emails(&mailbox.ids, "other", false)
                    .unwrap(),
            )
        }
        Change::RulesBeforeSend => service.invalidate(""),
        Change::MuteAndUnmute => {
            let original = service.settings.get().unwrap();
            let mut muted = original.settings.notifications.clone();
            muted.muted_accounts = vec![mail.account_id.clone()];
            for prefs in [muted, original.settings.notifications.clone()] {
                service
                    .settings
                    .patch(SettingsPatch {
                        notifications: Some(prefs),
                        ..Default::default()
                    })
                    .unwrap();
            }
            service.settings_changed(&original);
        }
        Change::BadgeOnly => {
            let mut badge = service.settings.get().unwrap().settings.badge;
            badge.excluded_accounts = vec![mail.account_id.clone()];
            service
                .settings
                .patch(SettingsPatch {
                    badge: Some(badge),
                    ..Default::default()
                })
                .unwrap();
        }
        _ => {}
    }

    let (read, mut reads) = mpsc::unbounded_channel();
    let first_id = first[0].clone();
    let reader = mailbox.core.clone();
    let settings = service.settings.clone();
    let recognize: Recognize = Arc::new(move |id| {
        let hit = id == first_id;
        read.send(id.clone()).unwrap();
        if hit {
            let ids = &[id];
            match change {
                Change::MoveAfterHit => {
                    reader.move_emails(ids, "other", false).unwrap();
                }
                Change::ReadAfterHit => {
                    reader
                        .mail_flags(ids, Some(true), None, MailChangeSource::User)
                        .unwrap();
                }
                Change::ArchiveAfterHit => reader.mail_archive(ids).unwrap(),
                Change::BlockAfterHit => {
                    reader
                        .set_sender_rule(
                            "0@example.test",
                            mailx_core::SenderRuleState {
                                is_blocked: true,
                                ..Default::default()
                            },
                        )
                        .unwrap();
                }
                Change::HidePreview => {
                    settings
                        .patch(SettingsPatch {
                            notifications: Some(NotificationSettings {
                                show_preview: false,
                                ..Default::default()
                            }),
                            ..Default::default()
                        })
                        .unwrap();
                }
                _ => {}
            }
        }
        Box::pin(async move { hit })
    });
    let (request, mut sent) = mpsc::unbounded_channel();
    let transport: scheduler::Transport = Arc::new(move |prepared, context| {
        let push = matches!(context, ResponseContext::WebPush);
        let body: Value = if push {
            browser.decode(&prepared).unwrap()
        } else {
            serde_json::from_slice(&prepared.body).unwrap()
        };
        let kind = if push { &body["kind"] } else { &body["event"] };
        if kind == "test" {
            return Box::pin(async { Outcome::Accepted });
        }
        request
            .send((push, kind.clone(), body["count"].clone()))
            .unwrap();
        Box::pin(async move {
            if matches!(change, Change::RetryAfterMove | Change::RulesBeforeRetry) {
                Outcome::RateLimited(None)
            } else {
                Outcome::Accepted
            }
        })
    });
    let core = mailbox.core.clone();
    let worker = tokio::spawn(scheduler::run(
        service.clone(),
        Box::new(move |source, ids| recheck(&core, source, ids)),
        service.rx.lock().unwrap().take().unwrap(),
        transport,
        Arc::new(SyntheticReader(recognize)),
    ));
    let cancelled = matches!(
        change,
        Change::MoveBoth | Change::MuteAndUnmute | Change::RulesBeforeSend
    );
    let both = matches!(
        change,
        Change::UndoFirst | Change::RetryAfterMove | Change::RulesBeforeRetry | Change::BadgeOnly
    );
    if !cancelled {
        let mut recipients = Vec::new();
        for _ in 0..=usize::from(external) {
            let (push, kind, count) = tokio::time::timeout(Duration::from_secs(8), sent.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                kind,
                if push && both {
                    "verificationMail"
                } else {
                    "newMail"
                },
                "{change:?}"
            );
            assert_eq!(
                count,
                if both || change == Change::HidePreview {
                    2
                } else {
                    1
                },
                "{change:?}"
            );
            assert!(!recipients.contains(&push));
            recipients.push(push);
        }
    }
    if change == Change::RetryAfterMove {
        mailbox.core.move_emails(first, "other", false).unwrap();
    }
    if change == Change::RulesBeforeRetry {
        service.invalidate("");
    }
    // A successful probe through each serial queue proves its earlier batch has settled.
    assert_eq!(service.test_push(grant, owner.clone()).await, "accepted");
    if let Some(target) = target {
        assert_eq!(
            service
                .test(target.id, target.revision, owner.clone())
                .await,
            "accepted"
        );
    }
    if let Some(moved) = pending {
        mailbox.core.undo_move(&moved.batch_id).unwrap();
        assert_eq!(
            mailbox
                .core
                .unread_inbox_email_ids(&mailbox.ids)
                .unwrap()
                .len(),
            2
        );
    }
    let expected_reads: &[String] = match change {
        Change::MoveBoth | Change::MuteAndUnmute | Change::RulesBeforeSend => &[],
        Change::MoveFirst => &mailbox.ids[1..],
        Change::HidePreview => first,
        _ => &mailbox.ids,
    };
    let actual_reads: Vec<_> = std::iter::from_fn(|| reads.try_recv().ok()).collect();
    assert_eq!(actual_reads, expected_reads, "{change:?}");
    assert!(sent.try_recv().is_err(), "{change:?}");
    worker.abort();
    let _ = worker.await;
}
