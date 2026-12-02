use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use tempfile::TempDir;

use super::*;

struct Fixture {
    _directory: TempDir,
    core: MailxCore,
    ids: Vec<String>,
    db: Connection,
    events: Arc<Mutex<Vec<MailStateChanged>>>,
}

fn fixture() -> Fixture {
    let directory = TempDir::new().unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let raw = b"Content-Type: text/plain; charset=utf-8\r\n\r\nbody";
    let (core, ids) = MailxCore::body_test_fixture_with_events(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[raw, raw, raw],
        Arc::new(move |event: &CoreEvent| {
            if let CoreEvent::MailStateChanged(event) = event {
                sink.lock().unwrap().push(event.clone());
            }
        }),
    )
    .unwrap();
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    Fixture {
        _directory: directory,
        core,
        ids,
        db,
        events,
    }
}

fn archived(f: &Fixture, index: usize) -> bool {
    f.core.get_email(&f.ids[index]).unwrap().summary.archived
}

#[tokio::test]
async fn bulk_flags_do_not_read_detail_or_compute_received_as() {
    let f = fixture();
    // Reader-only data is deliberately unreadable.
    f.db.execute("UPDATE messages SET cc_addresses = 'invalid JSON'", [])
        .unwrap();
    let results = f
        .core
        .mail_flags(&f.ids, Some(true), None, MailChangeSource::Mcp)
        .unwrap();
    assert_eq!(results.len(), f.ids.len());
    assert!(
        results
            .iter()
            .all(|result| result.is_read.as_ref().unwrap().is_ok())
    );
}

#[tokio::test]
async fn flags_report_each_field_and_partial_failure_with_one_local_event() {
    let f = fixture();
    f.db.execute("UPDATE folders SET can_flag = 0", []).unwrap();
    let results = f
        .core
        .mail_flags(
            &[
                f.ids[0].clone(),
                uuid::Uuid::new_v4().to_string(),
                f.ids[1].clone(),
            ],
            Some(true),
            Some(true),
            MailChangeSource::Mcp,
        )
        .unwrap();
    assert_eq!(results[0].is_read, Some(Ok(FlagChange::Queued)));
    assert_eq!(results[0].is_starred, Some(Ok(FlagChange::LocalOnly)));
    assert_eq!(
        results[1]
            .is_read
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(
        results[1]
            .is_starred
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert!(f.core.get_email(&f.ids[1]).unwrap().summary.is_read);
    let events = f.events.lock().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, MailStateChangeKind::Flags);
    assert_eq!(events[0].source, MailChangeSource::Mcp);
    assert_eq!(events[0].changed_count, 2);
    assert_eq!(events[0].email_ids, [f.ids[0].clone(), f.ids[1].clone()]);
    assert!(events[0].undo_token.is_none());
}

#[tokio::test]
async fn flags_validate_the_batch_and_do_not_announce_noops() {
    let f = fixture();
    assert_eq!(
        f.core
            .mail_flags(&f.ids, None, None, MailChangeSource::Ai)
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
    f.core
        .set_message_flag(&f.ids[0], super::super::MessageFlag::Read, false)
        .unwrap();
    assert!(f.events.lock().unwrap().is_empty());
    f.core
        .set_message_flag(&f.ids[0], super::super::MessageFlag::Starred, true)
        .unwrap();
    let events = f.events.lock().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].source, MailChangeSource::User);
}

#[tokio::test]
async fn archive_refuses_the_entire_batch_without_an_event() {
    let f = fixture();
    assert_eq!(
        f.core
            .change_email_archive(
                &[f.ids[0].clone(), "missing".into()],
                true,
                MailChangeSource::Mcp
            )
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert!(!archived(&f, 0));
    assert!(f.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn archive_undo_restores_only_new_changes_and_is_single_use() {
    let f = fixture();
    f.core.mail_archive(&[f.ids[0].clone()]).unwrap();
    f.events.lock().unwrap().clear();
    let result = f
        .core
        .change_email_archive(&f.ids, true, MailChangeSource::Mcp)
        .unwrap();
    assert_eq!(result.processed_count, 3);
    assert_eq!(result.changed_count, 2);
    let token = result.undo_token.unwrap();
    {
        let events = f.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].undo_token.as_deref(), Some(token.as_str()));
        assert_eq!(events[0].changed_count, 2);
    }
    f.core.undo_archive(&token).unwrap();
    assert!(archived(&f, 0));
    assert!(!archived(&f, 1));
    assert!(!archived(&f, 2));
    assert_eq!(
        f.core.undo_archive(&token).unwrap_err().code,
        ErrorCode::NotFound
    );
    let events = f.events.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].kind, MailStateChangeKind::UndoArchive);
    assert!(events[1].undo_token.is_none());
}

#[tokio::test]
async fn shared_message_ids_are_counted_and_restored_together() {
    let f = fixture();
    f.db.execute(
        "UPDATE messages SET message_id_header = 'shared@test' WHERE uid IN (1, 2)",
        [],
    )
    .unwrap();
    let result = f
        .core
        .change_email_archive(&[f.ids[0].clone()], true, MailChangeSource::Ai)
        .unwrap();
    assert_eq!(result.processed_count, 1);
    assert_eq!(result.changed_count, 2);
    assert!(archived(&f, 0) && archived(&f, 1));
    assert!(!archived(&f, 2));
    assert_eq!(f.events.lock().unwrap()[0].email_ids.len(), 2);
    f.core.undo_archive(&result.undo_token.unwrap()).unwrap();
    assert!(!archived(&f, 0) && !archived(&f, 1));
}

#[tokio::test]
async fn later_user_noop_invalidates_an_agent_undo() {
    let f = fixture();
    let result = f
        .core
        .change_email_archive(&[f.ids[0].clone()], true, MailChangeSource::Mcp)
        .unwrap();
    // The user expressly chooses this state after the agent. Their choice wins,
    // even though it happens to require no new database write.
    f.core.mail_archive(&[f.ids[0].clone()]).unwrap();
    assert_eq!(
        f.core
            .undo_archive(&result.undo_token.unwrap())
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert!(archived(&f, 0));
    assert_eq!(f.events.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn unarchive_undo_does_not_overwrite_a_later_round_trip() {
    let f = fixture();
    f.core.mail_archive(&f.ids).unwrap();
    let result = f
        .core
        .change_email_archive(&f.ids, false, MailChangeSource::Mcp)
        .unwrap();
    f.core.mail_archive(&[f.ids[0].clone()]).unwrap();
    f.core.unarchive_emails(&[f.ids[0].clone()]).unwrap();
    assert_eq!(
        f.core
            .undo_archive(&result.undo_token.unwrap())
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert!(
        f.ids
            .iter()
            .all(|id| !f.core.get_email(id).unwrap().summary.archived)
    );
}

#[tokio::test]
async fn undo_is_atomic_if_persisted_state_no_longer_matches() {
    let f = fixture();
    let result = f
        .core
        .change_email_archive(&f.ids, true, MailChangeSource::Mcp)
        .unwrap();
    f.db.execute(
        "UPDATE message_archives SET archived_at = 'changed' WHERE archive_key = ?1",
        [format!("i:{}", f.ids[1])],
    )
    .unwrap();
    assert_eq!(
        f.core
            .undo_archive(&result.undo_token.unwrap())
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert!(
        f.ids
            .iter()
            .all(|id| f.core.get_email(id).unwrap().summary.archived)
    );
}

#[tokio::test]
async fn expired_receipts_cannot_restore_mail() {
    let f = fixture();
    let result = f
        .core
        .change_email_archive(&f.ids, true, MailChangeSource::Mcp)
        .unwrap();
    // Expire the receipt without subtracting from the platform clock: a fresh
    // Windows runner may not have a representable instant one lifetime ago.
    f.core.archive_undo.lock().unwrap().receipts[0].expires_at = Instant::now();
    f.events.lock().unwrap().clear();
    assert_eq!(
        f.core
            .undo_archive(&result.undo_token.unwrap())
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert!((0..f.ids.len()).all(|index| archived(&f, index)));
    assert!(f.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn archive_event_bounds_id_hints_but_counts_every_shared_copy() {
    let f = fixture();
    f.db.execute("UPDATE messages SET message_id_header = 'shared@test'", [])
        .unwrap();
    for uid in 4..=505 {
        f.db.execute(
            "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity,
             uid, subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
             received_at, size, is_read, is_flagged, flags, has_attachment, remote_state, updated_at, message_id_header)
             SELECT ?1, account_id, mailbox_source_id, folder_id, uid_validity,
             ?2, subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
             received_at, size, is_read, is_flagged, flags, has_attachment, remote_state, updated_at, message_id_header
             FROM messages WHERE id = ?3",
            rusqlite::params![uuid::Uuid::new_v4().to_string(), uid, f.ids[0]],
        ).unwrap();
    }
    let result = f
        .core
        .change_email_archive(&[f.ids[0].clone()], true, MailChangeSource::Mcp)
        .unwrap();
    assert_eq!(result.changed_count, 505);
    let events = f.events.lock().unwrap();
    assert_eq!(events[0].changed_count, 505);
    assert_eq!(events[0].email_ids.len(), 500);
    assert_eq!(events[0].account_ids.len(), 1);
}

#[tokio::test]
async fn partial_archive_reports_skips_and_its_undo_covers_only_processed_mail() {
    let f = fixture();
    let missing = uuid::Uuid::new_v4().to_string();
    let local = format!("local-sent:{}", uuid::Uuid::new_v4());
    let result = f
        .core
        .change_email_archive_partial(
            &[
                missing.clone(),
                f.ids[0].clone(),
                local.clone(),
                f.ids[1].clone(),
            ],
            true,
            true,
            MailChangeSource::User,
        )
        .unwrap();
    assert_eq!(result.skipped_ids, vec![missing.clone(), local]);
    assert_eq!(result.processed_count, 2);
    assert_eq!(result.changed_count, 2);
    assert!(archived(&f, 0) && archived(&f, 1) && !archived(&f, 2));
    f.core.mail_archive(&[f.ids[2].clone()]).unwrap();
    f.core
        .undo_archive(result.undo_token.as_deref().unwrap())
        .unwrap();
    assert!(!archived(&f, 0) && !archived(&f, 1) && archived(&f, 2));
    // Everything skipped changes nothing.
    assert_eq!(
        f.core
            .change_email_archive_partial(&[missing], true, true, MailChangeSource::User)
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    // Strict calls never report skips.
    let strict = f
        .core
        .change_email_archive(&[f.ids[0].clone()], true, MailChangeSource::User)
        .unwrap();
    assert!(strict.skipped_ids.is_empty());
}

#[tokio::test]
async fn partial_delete_reports_skips_and_undo_restores_only_processed_mail() {
    let f = fixture();
    let missing = uuid::Uuid::new_v4().to_string();
    let deletion = f
        .core
        .delete_emails_partial(&[f.ids[0].clone(), missing.clone()], true, true)
        .unwrap();
    assert_eq!(deletion.skipped_ids, vec![missing.clone()]);
    assert!(f.core.get_email(&f.ids[0]).is_err());
    f.core.undo_delete(&deletion.batch_id).unwrap();
    assert!(f.core.get_email(&f.ids[0]).is_ok());
    assert_eq!(
        f.core
            .delete_emails_partial(std::slice::from_ref(&missing), true, true)
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(
        f.core
            .delete_emails(&[f.ids[0].clone(), missing], true)
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert!(f.core.get_email(&f.ids[0]).is_ok());
}

#[tokio::test]
async fn batch_flags_report_each_message_once_in_input_order() {
    let f = fixture();
    f.db.execute("UPDATE folders SET can_flag = 0", []).unwrap();
    let missing = uuid::Uuid::new_v4().to_string();
    let local = format!("local-sent:{}", uuid::Uuid::new_v4());
    let outcome = f
        .core
        .set_emails_flag(
            &[
                f.ids[1].clone(),
                missing.clone(),
                f.ids[0].clone(),
                f.ids[1].clone(),
                local.clone(),
            ],
            MessageFlag::Starred,
            true,
        )
        .unwrap();
    let summary: Vec<_> = outcome
        .results
        .iter()
        .map(|item| (item.email_id.clone(), item.outcome, item.code))
        .collect();
    assert_eq!(
        summary,
        vec![
            (f.ids[1].clone(), FlagBatchItemOutcome::LocalOnly, None),
            (
                missing,
                FlagBatchItemOutcome::Failed,
                Some(ErrorCode::NotFound)
            ),
            (f.ids[0].clone(), FlagBatchItemOutcome::LocalOnly, None),
            (
                local,
                FlagBatchItemOutcome::Failed,
                Some(ErrorCode::NotFound)
            ),
        ]
    );
    let read = f
        .core
        .set_emails_flag(&[f.ids[2].clone()], MessageFlag::Read, true)
        .unwrap();
    assert_eq!(read.results[0].outcome, FlagBatchItemOutcome::Queued);
    let again = f
        .core
        .set_emails_flag(&[f.ids[2].clone()], MessageFlag::Read, true)
        .unwrap();
    assert_eq!(again.results[0].outcome, FlagBatchItemOutcome::Unchanged);
    assert_eq!(
        f.core
            .set_emails_flag(&[], MessageFlag::Read, true)
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
    let many: Vec<String> = (0..501).map(|n| format!("id-{n}")).collect();
    assert_eq!(
        f.core
            .set_emails_flag(&many, MessageFlag::Read, true)
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
    // Repeats count once toward the limit.
    let repeated = vec![f.ids[0].clone(); 600];
    assert_eq!(
        f.core
            .set_emails_flag(&repeated, MessageFlag::Read, true)
            .unwrap()
            .results
            .len(),
        1
    );
}
