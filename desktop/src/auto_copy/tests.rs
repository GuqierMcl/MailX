use super::*;
use mailx_core::{AppSettings, MailAddress, NewMailMessage, SupportedLocale};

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
fn a_burst_preserves_the_newest_pending_codes_with_two_busy_workers() {
    let mut policy = Policy::default();
    policy.apply(&snapshot(1, true));
    assert!(policy.enqueue(vec![message("first", 1)]));
    let first = policy.next_batch().unwrap();
    assert!(policy.enqueue(vec![message("second", 2)]));
    let second = policy.next_batch().unwrap();
    for i in 3..15 {
        assert!(!policy.enqueue(vec![message(&format!("pending-{i}"), i)]));
    }
    assert_eq!(policy.workers, 2);
    let pending = policy.next_batch().unwrap();
    assert_eq!(pending.messages.len(), MAX_CANDIDATES);
    assert_eq!(pending.messages[0].email_id, "pending-14");
    policy
        .write(pending.epoch, &pending.messages[0], deadline(), || Ok(()))
        .unwrap();
    for old in [first, second] {
        assert!(
            policy
                .write(old.epoch, &old.messages[0], deadline(), || panic!(
                    "old result"
                ))
                .is_err()
        );
    }
    assert!(policy.next_batch().is_none());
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
        policy
            .write(original_epoch, &message("old", 1), deadline(), || panic!(
                "revoked"
            ))
            .is_err()
    );
    policy.apply(&snapshot(3, true));
    assert!(
        policy
            .write(original_epoch, &message("old", 1), deadline(), || panic!(
                "previous opt-in"
            ))
            .is_err()
    );
    assert!(
        policy
            .write(policy.epoch, &message("new", 2), deadline(), || Ok(()))
            .is_ok()
    );
}

#[test]
fn late_old_results_and_duplicate_events_cannot_replace_a_newer_code() {
    let mut policy = Policy::default();
    policy.apply(&snapshot(1, true));
    let epoch = policy.epoch;
    policy
        .write(epoch, &message("new", 20), deadline(), || Ok(()))
        .unwrap();
    assert!(
        policy
            .write(epoch, &message("old", 10), deadline(), || panic!(
                "old result"
            ))
            .is_err()
    );
    assert!(
        policy
            .write(epoch, &message("new", 20), deadline(), || panic!(
                "duplicate event"
            ))
            .is_err()
    );
    assert!(
        policy
            .write(epoch, &message("new", 30), deadline(), || panic!(
                "duplicate id"
            ))
            .is_err()
    );
    assert!(
        policy
            .write(epoch, &message("latest", 30), deadline(), || Ok(()))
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
        policy
            .write(epoch, &candidate, deadline(), || Err(AppError::new(
                ErrorCode::Internal
            )))
            .is_err()
    );
    assert!(policy.copied.is_empty());
    assert!(policy.newest.is_none());
    assert!(
        policy
            .write(epoch, &candidate, Instant::now(), || panic!("expired"))
            .is_err()
    );
    assert!(
        policy
            .write(epoch, &candidate, deadline(), || Ok(()))
            .is_ok()
    );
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
                    2 => DateTime::from_timestamp(2001, 0).unwrap().to_rfc3339(),
                    _ => DateTime::from_timestamp(1900 + i, 0).unwrap().to_rfc3339(),
                },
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
        policy
            .write(
                policy.epoch,
                &message(&i.to_string(), i as i64),
                deadline(),
                || Ok(()),
            )
            .unwrap();
    }
    assert_eq!(policy.copied.len(), MAX_COPIED);
}
