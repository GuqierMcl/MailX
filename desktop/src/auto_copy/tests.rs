use super::*;
use mailx_core::{AppSettings, MailAddress, NewMailMessage, NotificationScope, SupportedLocale};

fn snapshot(revision: u64, enabled: bool) -> SettingsSnapshot {
    let mut settings = AppSettings::default();
    settings.mail.auto_copy_verification_codes = enabled;
    settings.notifications.enabled = false;
    settings.notifications.show_preview = false;
    SettingsSnapshot {
        settings,
        revision,
        effective_locale: SupportedLocale::ZhCn,
        stored: false,
        recovered: false,
    }
}

fn message(id: &str, seconds: i64) -> Message {
    Message {
        email_id: id.into(),
        received_at: DateTime::from_timestamp(seconds, 0).unwrap(),
    }
}

fn deadline() -> Instant {
    Instant::now() + BATCH_TIMEOUT
}

/// The policy half of `AutoCopy::write`, for tests that drive `Policy` directly.
fn write(
    policy: &mut Policy,
    epoch: u64,
    message: &Message,
    deadline: Instant,
    write: impl FnOnce() -> Result<(), AppError>,
) -> Result<(), AppError> {
    policy.admit(epoch, message, deadline)?;
    write()?;
    policy.record(message);
    Ok(())
}

#[test]
fn queued_events_capture_consent_before_the_worker_starts() {
    let mut policy = Policy::default();
    policy.apply(&snapshot(1, false));
    assert!(!policy.enqueue(vec![message("while-disabled", 1)]));
    policy.apply(&snapshot(2, true));
    assert!(policy.pending.is_none());
    assert!(policy.enqueue(vec![message("before-revocation", 2)]));
    policy.apply(&snapshot(3, false));
    policy.apply(&snapshot(4, true));
    // The scheduled worker has not started yet. Its event was removed when
    // consent was revoked, rather than being assigned the new opt-in epoch.
    assert!(policy.next_batch().is_none());
    assert_eq!(policy.workers, 0);
    assert!(policy.enqueue(vec![message("after-reenable", 3)]));
    let batch = policy.next_batch().unwrap();
    assert_eq!(batch.epoch, policy.epoch);
    assert_eq!(batch.messages[0].email_id, "after-reenable");
}

#[test]
fn a_burst_preserves_the_newest_pending_codes_with_one_busy_worker() {
    let mut policy = Policy::default();
    policy.apply(&snapshot(1, true));
    assert!(policy.enqueue(vec![message("first", 1)]));
    let first = policy.next_batch().unwrap();
    for i in 2..15 {
        assert!(!policy.enqueue(vec![message(&format!("pending-{i}"), i)]));
    }
    assert_eq!(policy.workers, MAX_WORKERS);
    let pending = policy.next_batch().unwrap();
    assert_eq!(pending.messages.len(), MAX_CANDIDATES);
    assert_eq!(pending.messages[0].email_id, "pending-14");
    write(
        &mut policy,
        pending.epoch,
        &pending.messages[0],
        deadline(),
        || Ok(()),
    )
    .unwrap();
    assert!(
        write(
            &mut policy,
            first.epoch,
            &first.messages[0],
            deadline(),
            || { panic!("old result") }
        )
        .is_err()
    );
    assert!(policy.next_batch().is_none());
    assert_eq!(policy.workers, 0);
    assert!(policy.enqueue(vec![message("next", 20)]));
}

#[test]
fn opt_out_and_reenable_reject_in_flight_work_and_late_snapshots() {
    let mut policy = Policy::default();
    policy.apply(&snapshot(1, true));
    let original_epoch = policy.epoch;
    policy.apply(&snapshot(2, false));
    policy.apply(&snapshot(1, true));
    assert!(!policy.enabled);
    assert!(
        write(
            &mut policy,
            original_epoch,
            &message("old", 1),
            deadline(),
            || panic!("revoked")
        )
        .is_err()
    );
    policy.apply(&snapshot(3, true));
    assert!(
        write(
            &mut policy,
            original_epoch,
            &message("old", 1),
            deadline(),
            || panic!("previous opt-in")
        )
        .is_err()
    );
    let epoch = policy.epoch;
    assert!(
        write(
            &mut policy,
            epoch,
            &message("new", 2),
            deadline(),
            || Ok(())
        )
        .is_ok()
    );
}

#[test]
fn late_old_results_and_duplicate_events_cannot_replace_a_newer_code() {
    let mut policy = Policy::default();
    policy.apply(&snapshot(1, true));
    let epoch = policy.epoch;
    write(&mut policy, epoch, &message("new", 20), deadline(), || {
        Ok(())
    })
    .unwrap();
    assert!(
        write(
            &mut policy,
            epoch,
            &message("old", 10),
            deadline(),
            || panic!("old result")
        )
        .is_err()
    );
    assert!(
        write(
            &mut policy,
            epoch,
            &message("new", 20),
            deadline(),
            || panic!("duplicate event")
        )
        .is_err()
    );
    assert!(
        write(
            &mut policy,
            epoch,
            &message("new", 30),
            deadline(),
            || panic!("duplicate id")
        )
        .is_err()
    );
    assert!(
        write(
            &mut policy,
            epoch,
            &message("latest", 30),
            deadline(),
            || Ok(())
        )
        .is_ok()
    );
}

#[test]
fn clipboard_failure_does_not_consume_the_candidate_and_expired_work_does_not_write() {
    let mut policy = Policy::default();
    policy.apply(&snapshot(1, true));
    let epoch = policy.epoch;
    let candidate = message("code", 1);
    assert!(
        write(&mut policy, epoch, &candidate, deadline(), || Err(
            AppError::new(ErrorCode::Internal)
        ))
        .is_err()
    );
    assert!(policy.copied.is_empty());
    assert!(policy.newest.is_none());
    assert!(
        write(&mut policy, epoch, &candidate, Instant::now(), || panic!(
            "expired"
        ))
        .is_err()
    );
    assert!(write(&mut policy, epoch, &candidate, deadline(), || Ok(())).is_ok());
}

#[test]
fn candidate_selection_is_recent_sorted_bounded_and_ignores_ordinary_mail() {
    let now = DateTime::from_timestamp(2000, 0).unwrap();
    let mail = NewMail {
        account_id: "account".into(),
        account_name: "Test".into(),
        count: 12,
        messages: (0..12)
            .map(|i| NewMailMessage {
                email_id: format!("{i:02}"),
                from: MailAddress {
                    name: None,
                    address: "test@example.test".into(),
                },
                subject: if i == 11 {
                    "Invoice 123456"
                } else {
                    "Your verification code"
                }
                .into(),
                received_at: match i {
                    0 => "invalid".into(),
                    1 => DateTime::from_timestamp(1000, 0).unwrap().to_rfc3339(),
                    2 => DateTime::from_timestamp(2300, 0).unwrap().to_rfc3339(),
                    _ => DateTime::from_timestamp(1900 + i, 0).unwrap().to_rfc3339(),
                },
                is_priority: false,
                in_main_list: true,
            })
            .collect(),
    };
    let selected = candidates(&mail, now);
    assert_eq!(
        selected
            .iter()
            .map(|m| m.email_id.as_str())
            .collect::<Vec<_>>(),
        ["10", "09", "08", "07", "06"]
    );
}

#[test]
fn successful_copy_history_is_bounded() {
    let mut policy = Policy::default();
    policy.apply(&snapshot(1, true));
    for i in 0..MAX_COPIED + 10 {
        let epoch = policy.epoch;
        write(
            &mut policy,
            epoch,
            &message(&i.to_string(), i as i64),
            deadline(),
            || Ok(()),
        )
        .unwrap();
    }
    assert_eq!(policy.copied.len(), MAX_COPIED);
}

#[test]
fn new_mail_admission_never_waits_on_the_clipboard() {
    let auto = AutoCopy::default();
    let enabled = snapshot(1, true);
    auto.settings_changed(&enabled);
    let epoch = auto.policy().epoch;
    auto.write(&enabled, epoch, &message("code", 1), deadline(), || {
        // What a NewMail event on a core worker thread does mid-write.
        assert!(auto.policy.try_lock().is_ok());
        assert!(auto.policy().enqueue(vec![message("arriving", 2)]));
        Ok(())
    })
    .unwrap();
    let policy = auto.policy();
    assert_eq!(policy.copied, ["code"]);
    assert_eq!(
        policy.pending.as_ref().unwrap().messages[0].email_id,
        "arriving"
    );
}

#[test]
fn opt_out_waits_for_an_admitted_write_and_rejects_later_ones() {
    let auto = std::sync::Arc::new(AutoCopy::default());
    let enabled = snapshot(1, true);
    auto.settings_changed(&enabled);
    let epoch = auto.policy().epoch;
    let (started, wait) = std::sync::mpsc::channel();
    let mut opt_out = None;
    auto.write(&enabled, epoch, &message("code", 1), deadline(), || {
        let auto = auto.clone();
        opt_out = Some(std::thread::spawn(move || {
            started.send(()).unwrap();
            auto.settings_changed(&snapshot(2, false));
        }));
        wait.recv().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(!opt_out.as_ref().unwrap().is_finished());
        Ok(())
    })
    .unwrap();
    opt_out.unwrap().join().unwrap();
    assert!(!auto.policy().enabled);
    assert!(
        auto.write(&enabled, epoch, &message("later", 2), deadline(), || {
            panic!("revoked")
        })
        .is_err()
    );
}

#[test]
fn candidate_selection_tolerates_small_future_clock_skew_and_rejects_far_future() {
    let now = DateTime::from_timestamp(2000, 0).unwrap();
    let mail = NewMail {
        account_id: "account".into(),
        account_name: "Test".into(),
        count: 2,
        messages: vec![
            NewMailMessage {
                email_id: "skewed".into(),
                from: MailAddress {
                    name: None,
                    address: "auth@example.test".into(),
                },
                subject: "Your verification code".into(),
                received_at: DateTime::from_timestamp(2045, 0).unwrap().to_rfc3339(),
                is_priority: false,
                in_main_list: false,
            },
            NewMailMessage {
                email_id: "far-future".into(),
                from: MailAddress {
                    name: None,
                    address: "auth@example.test".into(),
                },
                subject: "Your verification code".into(),
                received_at: DateTime::from_timestamp(2300, 0).unwrap().to_rfc3339(),
                is_priority: false,
                in_main_list: true,
            },
        ],
    };
    let selected = candidates(&mail, now);
    assert_eq!(
        selected
            .iter()
            .map(|m| m.email_id.as_str())
            .collect::<Vec<_>>(),
        ["skewed"]
    );
}

#[test]
fn notification_scope_and_mutes_never_suppress_or_revoke_auto_copy() {
    let mut policy = Policy::default();
    policy.apply(&snapshot(1, true));
    let initial_epoch = policy.epoch;

    assert!(policy.enqueue(vec![message("pending-code", 10)]));

    let mut priority_and_muted = snapshot(2, true);
    priority_and_muted.settings.notifications.enabled = false;
    priority_and_muted.settings.notifications.priority_only = true;
    priority_and_muted.settings.notifications.scope = NotificationScope::PriorityOnly;
    priority_and_muted.settings.notifications.muted_accounts = vec!["acc-1".into()];
    priority_and_muted.settings.notifications.muted_senders = vec!["codes@example.test".into()];
    policy.apply(&priority_and_muted);

    assert_eq!(policy.epoch, initial_epoch);
    let batch = policy.next_batch().unwrap();
    assert_eq!(batch.messages.len(), 1);
    assert_eq!(batch.messages[0].email_id, "pending-code");
    assert!(
        write(
            &mut policy,
            batch.epoch,
            &batch.messages[0],
            deadline(),
            || Ok(())
        )
        .is_ok()
    );
    assert!(policy.next_batch().is_none());

    let mut main_list_only = snapshot(3, true);
    main_list_only.settings.notifications.scope = NotificationScope::MainList;
    policy.apply(&main_list_only);
    assert_eq!(policy.epoch, initial_epoch);
    assert!(policy.enqueue(vec![message("after-scope-change", 20)]));
    assert!(
        policy
            .admit(
                initial_epoch,
                &message("after-scope-change", 20),
                deadline()
            )
            .is_ok()
    );
}
