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
async fn shared_headers_never_expand_an_archive_receipt() {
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
    assert_eq!(result.changed_count, 1);
    assert!(archived(&f, 0) && !archived(&f, 1));
    assert!(!archived(&f, 2));
    assert_eq!(f.events.lock().unwrap()[0].email_ids.len(), 1);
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
async fn archive_event_bounds_ids_to_the_exact_batch_even_with_505_matching_headers() {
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
    let ids =
        f.db.prepare("SELECT id FROM messages ORDER BY uid LIMIT 500")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
    let result = f
        .core
        .change_email_archive(&ids, true, MailChangeSource::Mcp)
        .unwrap();
    assert_eq!(result.changed_count, 500);
    assert_eq!(
        f.db.query_row("SELECT count(*) FROM message_archives", [], |r| r
            .get::<_, u32>(0))
            .unwrap(),
        500
    );
    let events = f.events.lock().unwrap();
    assert_eq!(events[0].changed_count, 500);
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

#[allow(clippy::too_many_arguments)]
fn insert_folder(
    db: &Connection,
    id: &str,
    parent_id: Option<&str>,
    remote_name: &str,
    display_name: &str,
    role: &str,
    selectable: bool,
    unread_count: i64,
) {
    db.execute(
        "INSERT INTO folders (
            id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role,
            selectable, attributes, unread_count, total_count, can_flag, origin, synced_at
         )
         SELECT ?1, account_id, mailbox_source_id, ?2, ?6, ?3, '/', ?4, ?5, '[]', ?7, ?7, 1,
                'remote', '2026-01-01T00:00:00Z'
         FROM folders WHERE role = 'inbox' LIMIT 1",
        rusqlite::params![
            id,
            remote_name,
            display_name,
            role,
            selectable,
            parent_id,
            unread_count
        ],
    )
    .unwrap();
}

fn insert_message_in_folder(db: &Connection, id: &str, folder_id: &str, uid: u32, is_read: bool) {
    db.execute(
        "INSERT INTO messages (
            id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
            subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
            received_at, size, is_read, is_flagged, flags, has_attachment,
            remote_state, updated_at, sync_link_state
         )
         SELECT ?1, account_id, mailbox_source_id, ?2, uid_validity, ?3,
                subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
                received_at, size, ?4, 0, flags, 0, 'present', updated_at, 'linked'
         FROM messages LIMIT 1",
        rusqlite::params![id, folder_id, uid, is_read],
    )
    .unwrap();
}

fn folder_unread(db: &Connection, folder_id: &str) -> i64 {
    db.query_row(
        "SELECT unread_count FROM folders WHERE id = ?1",
        [folder_id],
        |r| r.get(0),
    )
    .unwrap()
}

fn message_is_read(db: &Connection, message_id: &str) -> bool {
    db.query_row(
        "SELECT is_read FROM messages WHERE id = ?1",
        [message_id],
        |r| r.get(0),
    )
    .unwrap()
}

#[tokio::test]
async fn mark_scope_read_folder_recursively_marks_subtrees_and_excludes_archived_snoozed() {
    let f = fixture();
    let inbox_id: String =
        f.db.query_row("SELECT id FROM folders WHERE role = 'inbox'", [], |r| {
            r.get(0)
        })
        .unwrap();
    // Archive ids[1], snooze ids[2], leave ids[0] visible unread in Inbox.
    f.core.mail_archive(&[f.ids[1].clone()]).unwrap();
    let future = (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
    f.core
        .change_email_snooze(&[f.ids[2].clone()], Some(&future), MailChangeSource::User)
        .unwrap();
    // Add a \Noselect parent with selectable unread child & grandchild, a Trash child with an `other` subfolder (must be pruned!), plus Junk, Trash, Drafts, Sent.
    insert_folder(
        &f.db, "f-parent", None, "Projects", "Projects", "other", false, 0,
    );
    insert_folder(
        &f.db,
        "f-child",
        Some("f-parent"),
        "Projects/Alpha",
        "Alpha",
        "other",
        true,
        1,
    );
    insert_folder(
        &f.db,
        "f-grand",
        Some("f-child"),
        "Projects/Alpha/Deep",
        "Deep",
        "other",
        true,
        1,
    );
    insert_folder(
        &f.db,
        "f-parent-trash",
        Some("f-parent"),
        "Projects/Trash",
        "Trash",
        "trash",
        true,
        1,
    );
    insert_folder(
        &f.db,
        "f-under-trash",
        Some("f-parent-trash"),
        "Projects/Trash/Nested",
        "Nested",
        "other",
        true,
        1,
    );
    insert_folder(&f.db, "f-junk", None, "Junk", "Junk", "junk", true, 1);
    insert_folder(&f.db, "f-trash", None, "Trash", "Trash", "trash", true, 1);
    insert_folder(
        &f.db, "f-drafts", None, "Drafts", "Drafts", "drafts", true, 1,
    );
    insert_folder(&f.db, "f-sent", None, "Sent", "Sent", "sent", true, 1);
    insert_message_in_folder(&f.db, "m-child", "f-child", 101, false);
    insert_message_in_folder(&f.db, "m-grand", "f-grand", 102, false);
    insert_message_in_folder(&f.db, "m-under-trash", "f-under-trash", 107, false);
    insert_message_in_folder(&f.db, "m-junk", "f-junk", 103, false);
    insert_message_in_folder(&f.db, "m-trash", "f-trash", 104, false);
    insert_message_in_folder(&f.db, "m-drafts", "f-drafts", 105, false);
    insert_message_in_folder(&f.db, "m-sent", "f-sent", 106, false);

    // Give ids[0] (Inbox) and m-child (non-Inbox) a shared Message-ID with an awakened snooze reminder.
    f.db.execute(
        "UPDATE messages SET message_id_header = 'shared-snooze@test' WHERE id IN (?1, 'm-child')",
        [&f.ids[0]],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_snoozes (account_id, mailbox_source_id, archive_key, snoozed_at, snoozed_until, awakened_at, reminder_dismissed)
         SELECT account_id, mailbox_source_id, 'i:'||id, '2026-01-01T00:00:00Z', NULL, '2026-01-01T00:00:00Z', 0
         FROM messages WHERE id = ?1",
        [&f.ids[0]],
    )
    .unwrap();

    // 0. MarkReadScope serde round-trip & deny_unknown_fields check.
    assert!(
        serde_json::from_value::<crate::MarkReadScope>(serde_json::json!({
            "kind": "folder",
            "folderId": "f-parent"
        }))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<crate::MarkReadScope>(serde_json::json!({
            "kind": "account",
            "accountId": "a1"
        }))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<crate::MarkReadScope>(serde_json::json!({
            "kind": "archived",
            "accountId": null
        }))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<crate::MarkReadScope>(serde_json::json!({
            "kind": "unifiedRole",
            "role": "inbox"
        }))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<crate::MarkReadScope>(serde_json::json!({
            "kind": "folder",
            "folderId": "f-parent",
            "unexpected": true
        }))
        .is_err()
    );

    // 1. Drafts and Sent are rejected with Validation.
    assert_eq!(
        f.core
            .mark_scope_read(crate::MarkReadScope::Folder {
                folder_id: "f-drafts".into()
            })
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
    assert_eq!(
        f.core
            .mark_scope_read(crate::MarkReadScope::Folder {
                folder_id: "f-sent".into()
            })
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );

    // 2. Marking a \Noselect parent recursively marks selectable descendants without
    //    traversing through an excluded Trash child into its `other` subfolder, and
    //    must NOT dismiss the Inbox copy's awakened snooze reminder.
    let tree_out = f
        .core
        .mark_scope_read(crate::MarkReadScope::Folder {
            folder_id: "f-parent".into(),
        })
        .unwrap();
    assert_eq!(tree_out.changed_count, 2);
    assert!(message_is_read(&f.db, "m-child"));
    assert!(message_is_read(&f.db, "m-grand"));
    assert!(!message_is_read(&f.db, "m-under-trash"));
    assert_eq!(folder_unread(&f.db, "f-child"), 0);
    assert_eq!(folder_unread(&f.db, "f-grand"), 0);
    assert_eq!(folder_unread(&f.db, "f-under-trash"), 1);
    let dismissed_before_inbox: bool =
        f.db.query_row(
            "SELECT reminder_dismissed FROM message_snoozes WHERE archive_key = 'i:'||?1",
            [&f.ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!dismissed_before_inbox);

    // 3. Marking Inbox marks visible inbox mail (ids[0]), leaves archived (ids[1]) and
    //    snoozed (ids[2]) unread, and dismisses the Inbox copy's snooze_pending reminder.
    let inbox_out = f
        .core
        .mark_scope_read(crate::MarkReadScope::Folder {
            folder_id: inbox_id,
        })
        .unwrap();
    assert_eq!(inbox_out.changed_count, 1);
    assert!(message_is_read(&f.db, &f.ids[0]));
    assert!(!message_is_read(&f.db, &f.ids[1]));
    assert!(!message_is_read(&f.db, &f.ids[2]));
    let dismissed: bool =
        f.db.query_row(
            "SELECT reminder_dismissed FROM message_snoozes WHERE archive_key = 'i:'||?1",
            [&f.ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert!(dismissed);

    // 4. Explicit Junk folder marks Junk unread; Trash stays untouched until requested.
    let junk_out = f
        .core
        .mark_scope_read(crate::MarkReadScope::Folder {
            folder_id: "f-junk".into(),
        })
        .unwrap();
    assert_eq!(junk_out.changed_count, 1);
    assert!(message_is_read(&f.db, "m-junk"));
    assert!(!message_is_read(&f.db, "m-trash"));
    assert!(!message_is_read(&f.db, "m-drafts"));
    assert!(!message_is_read(&f.db, "m-sent"));
}

#[tokio::test]
async fn mark_scope_read_account_archived_and_unified_scopes() {
    let f = fixture();
    let account_id: String =
        f.db.query_row("SELECT id FROM accounts LIMIT 1", [], |r| r.get(0))
            .unwrap();
    insert_folder(&f.db, "f-other", None, "Work", "Work", "other", true, 1);
    insert_folder(&f.db, "f-junk", None, "Junk", "Junk", "junk", true, 1);
    insert_folder(&f.db, "f-trash", None, "Trash", "Trash", "trash", true, 1);
    insert_message_in_folder(&f.db, "m-other", "f-other", 201, false);
    insert_message_in_folder(&f.db, "m-junk", "f-junk", 202, false);
    insert_message_in_folder(&f.db, "m-trash", "f-trash", 203, false);
    // Archive ids[1], snooze ids[2].
    f.core.mail_archive(&[f.ids[1].clone()]).unwrap();
    let future = (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
    f.core
        .change_email_snooze(&[f.ids[2].clone()], Some(&future), MailChangeSource::User)
        .unwrap();

    // Mark Archived scope marks only ids[1].
    let archived_out = f
        .core
        .mark_scope_read(crate::MarkReadScope::Archived {
            account_id: Some(account_id.clone()),
        })
        .unwrap();
    assert_eq!(archived_out.changed_count, 1);
    assert!(message_is_read(&f.db, &f.ids[1]));
    assert!(!message_is_read(&f.db, &f.ids[0]));

    // Reset ids[1] to unread so Account scope proves it includes archived mail too,
    // while excluding junk, trash, and snoozed.
    f.db.execute("UPDATE messages SET is_read = 0 WHERE id = ?1", [&f.ids[1]])
        .unwrap();
    let acct_out = f
        .core
        .mark_scope_read(crate::MarkReadScope::Account {
            account_id: account_id.clone(),
        })
        .unwrap();
    assert_eq!(acct_out.changed_count, 3); // ids[0] (inbox), ids[1] (archived), m-other
    assert!(message_is_read(&f.db, &f.ids[0]));
    assert!(message_is_read(&f.db, &f.ids[1]));
    assert!(message_is_read(&f.db, "m-other"));
    assert!(!message_is_read(&f.db, &f.ids[2])); // snoozed
    assert!(!message_is_read(&f.db, "m-junk"));
    assert!(!message_is_read(&f.db, "m-trash"));

    // UnifiedRole Trash marks m-trash, leaving m-junk unread.
    let trash_out = f
        .core
        .mark_scope_read(crate::MarkReadScope::UnifiedRole {
            role: crate::FolderRole::Trash,
        })
        .unwrap();
    assert_eq!(trash_out.changed_count, 1);
    assert!(message_is_read(&f.db, "m-trash"));
    assert!(!message_is_read(&f.db, "m-junk"));

    // UnifiedRole Drafts is invalid.
    assert_eq!(
        f.core
            .mark_scope_read(crate::MarkReadScope::UnifiedRole {
                role: crate::FolderRole::Drafts,
            })
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
}

#[tokio::test]
async fn mark_read_on_archive_or_delete_setting_marks_read_without_double_decrement() {
    let f = fixture();
    let inbox_id: String =
        f.db.query_row("SELECT id FROM folders WHERE role = 'inbox'", [], |r| {
            r.get(0)
        })
        .unwrap();
    f.db.execute(
        "UPDATE folders SET unread_count = 3, synced_at = '2026-01-01T00:00:00Z' WHERE id = ?1",
        [&inbox_id],
    )
    .unwrap();
    insert_folder(&f.db, "f-trash", None, "Trash", "Trash", "trash", true, 1);
    insert_message_in_folder(&f.db, "m-in-trash", "f-trash", 301, false);

    // Off by default: archiving does not mark read.
    f.core
        .change_email_archive(&[f.ids[0].clone()], true, MailChangeSource::User)
        .unwrap();
    assert!(!message_is_read(&f.db, &f.ids[0]));

    // Enable setting.
    f.core.set_mark_read_on_archive_or_delete(true);

    // MCP archive still does NOT auto-mark read.
    f.core
        .change_email_archive(&[f.ids[1].clone()], true, MailChangeSource::Mcp)
        .unwrap();
    assert!(!message_is_read(&f.db, &f.ids[1]));
    f.core.unarchive_emails(&[f.ids[1].clone()]).unwrap();

    // User archive DOES mark read in the same transaction, decrementing inbox unread_count once.
    let before_archive_unread = folder_unread(&f.db, &inbox_id);
    f.core
        .change_email_archive(&[f.ids[1].clone()], true, MailChangeSource::User)
        .unwrap();
    assert!(message_is_read(&f.db, &f.ids[1]));
    assert_eq!(folder_unread(&f.db, &inbox_id), before_archive_unread - 1);

    // User delete (moving to Trash) marks read without double-decrementing unread_count.
    let before_delete_unread = folder_unread(&f.db, &inbox_id);
    let deletion = f.core.delete_emails(&[f.ids[2].clone()], false).unwrap();
    assert!(!deletion.permanent);
    assert!(message_is_read(&f.db, &f.ids[2]));
    assert_eq!(folder_unread(&f.db, &inbox_id), before_delete_unread - 1);

    // Undoing delete must NOT inflate unread_count because the message is already read.
    f.core.undo_delete(&deletion.batch_id).unwrap();
    assert_eq!(folder_unread(&f.db, &inbox_id), before_delete_unread - 1);

    // A batch that hits ConfirmationRequired (m-in-trash is already in Trash) must roll back
    // without mutating is_read of an earlier unread message in the same batch.
    f.db.execute("UPDATE messages SET is_read = 0 WHERE id = ?1", [&f.ids[2]])
        .unwrap();
    let err = f
        .core
        .delete_emails(&[f.ids[2].clone(), "m-in-trash".into()], false)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ConfirmationRequired);
    assert!(!message_is_read(&f.db, &f.ids[2]));
    assert!(!message_is_read(&f.db, "m-in-trash"));
}

#[tokio::test]
async fn inbox_category_mark_read_and_archive_respect_focused_only_and_undo() {
    let f = fixture();
    // f.ids has 3 unread inbox messages. Make [0] notifications (folded), [1] notifications (priority passthrough), [2] newsletters (folded).
    f.db.execute(
        "UPDATE messages SET detected_category = 'notifications', from_address = 'notif@example.test' WHERE id = ?1",
        [&f.ids[0]],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET detected_category = 'notifications', from_address = 'vip-notif@example.test' WHERE id = ?1",
        [&f.ids[1]],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET detected_category = 'newsletters', from_address = 'news@example.test' WHERE id = ?1",
        [&f.ids[2]],
    )
    .unwrap();
    f.core
        .set_sender_rule(
            "vip-notif@example.test",
            crate::SenderRuleState {
                is_priority: true,
                is_blocked: false,
                category_override: None,
                show_in_main_list: false,
            },
        )
        .unwrap();

    // Mark read with focused_only = true touches only the folded notification [0], leaving priority [1] unread.
    let marked_folded = f
        .core
        .mark_scope_read(crate::MarkReadScope::InboxCategory {
            category: crate::MailCategory::notifications(),
            account_id: None,
            focused_only: true,
        })
        .unwrap();
    assert_eq!(marked_folded.changed_count, 1);
    assert!(message_is_read(&f.db, &f.ids[0]));
    assert!(!message_is_read(&f.db, &f.ids[1]));
    assert!(!message_is_read(&f.db, &f.ids[2]));

    // Mark read with focused_only = false also marks priority notification [1] read.
    let marked_all = f
        .core
        .mark_scope_read(crate::MarkReadScope::InboxCategory {
            category: crate::MailCategory::notifications(),
            account_id: None,
            focused_only: false,
        })
        .unwrap();
    assert_eq!(marked_all.changed_count, 1);
    assert!(message_is_read(&f.db, &f.ids[1]));

    // Archive with focused_only = true archives only folded [0] and supports undo.
    let archived_folded = f
        .core
        .archive_inbox_category(
            crate::ArchiveInboxCategoryRequest {
                category: crate::MailCategory::notifications(),
                account_id: None,
                account_ids: None,
                focused_only: true,
            },
            MailChangeSource::User,
        )
        .unwrap();
    assert_eq!(archived_folded.changed_count, 1);
    let token = archived_folded.undo_token.expect("undo token");
    let archived_count: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_archives", [], |r| r.get(0))
            .unwrap();
    assert_eq!(archived_count, 1);

    f.core.undo_archive(&token).unwrap();
    let after_undo: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_archives", [], |r| r.get(0))
            .unwrap();
    assert_eq!(after_undo, 0);

    // Archive with focused_only = false archives both [0] and [1], leaving newsletters [2] untouched.
    let archived_all = f
        .core
        .archive_inbox_category(
            crate::ArchiveInboxCategoryRequest {
                category: crate::MailCategory::notifications(),
                account_id: None,
                account_ids: None,
                focused_only: false,
            },
            MailChangeSource::User,
        )
        .unwrap();
    assert_eq!(archived_all.changed_count, 2);
}

#[tokio::test]
async fn profile_bulk_actions_preserve_mail_in_other_accounts() {
    let f = fixture();
    let other = f
        .core
        .accounts()
        .unwrap()
        .body_fixture_seed(&[42])
        .unwrap()
        .remove(0);
    let account_id = f.core.get_email(&f.ids[0]).unwrap().summary.account_id;
    let only_first = vec![account_id];
    let inbox = crate::MarkReadScope::UnifiedRole {
        role: crate::mail::FolderRole::Inbox,
    };

    f.db.execute(
        "UPDATE messages SET detected_category = 'notifications', message_id_header = 'shared@example.test'
         WHERE id IN (?1, ?2)",
        rusqlite::params![f.ids[0], other.message_id],
    ).unwrap();
    assert_eq!(
        f.core
            .mark_scope_read_for_accounts(inbox.clone(), Some(&[]))
            .unwrap()
            .changed_count,
        0
    );
    assert_eq!(
        f.core
            .mark_scope_read_for_accounts(inbox, Some(&only_first))
            .unwrap()
            .changed_count,
        3
    );
    assert!(!message_is_read(&f.db, &other.message_id));
    assert_eq!(
        f.core
            .mark_scope_read_for_accounts(
                crate::MarkReadScope::Account {
                    account_id: other.account_id.clone()
                },
                Some(&only_first),
            )
            .unwrap()
            .changed_count,
        0
    );

    let tag = f
        .core
        .create_mail_tag(
            &crate::mail::CreateMailTagRequest {
                name: "Follow up".into(),
                color: "#3b82f6".into(),
            },
            MailChangeSource::User,
        )
        .unwrap();
    f.core
        .set_email_tags(
            &crate::mail::SetEmailTagsRequest {
                undo_version: None,
                email_ids: vec![f.ids[0].clone(), other.message_id.clone()],
                add_tag_ids: vec![tag.id],
                remove_tag_ids: vec![],
            },
            false,
            MailChangeSource::User,
        )
        .unwrap();
    let count = |account_ids| {
        let tags = f.core.list_mail_tags_for_accounts(account_ids).unwrap();
        (tags[0].total_count, tags[0].unread_count)
    };
    assert_eq!(count(None), (2, 1));
    assert_eq!(count(Some(only_first.as_slice())), (1, 0));
    assert_eq!(count(Some(&[])), (0, 0));

    let archive = |account_id, account_ids| {
        f.core
            .archive_inbox_category(
                crate::ArchiveInboxCategoryRequest {
                    category: crate::MailCategory::notifications(),
                    account_id,
                    account_ids: Some(account_ids),
                    focused_only: false,
                },
                MailChangeSource::User,
            )
            .unwrap()
    };
    assert_eq!(archive(None, vec![]).changed_count, 0);
    assert_eq!(
        archive(Some(other.account_id.clone()), only_first.clone()).changed_count,
        0
    );
    let outcome = archive(None, only_first.clone());
    assert_eq!(outcome.changed_count, 1);
    assert!(archived(&f, 0));
    let archived_accounts: Vec<String> =
        f.db.prepare("SELECT account_id FROM message_archives")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
    assert_eq!(archived_accounts, only_first);
    f.core.undo_archive(&outcome.undo_token.unwrap()).unwrap();
    assert!(!archived(&f, 0));
    assert!(!message_is_read(&f.db, &other.message_id));
}
