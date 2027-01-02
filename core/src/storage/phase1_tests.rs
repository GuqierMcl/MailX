//! Phase 1 acceptance coverage: read paths no longer depend on
//! `folder_sync_cursors`, cursorless local folders behave as first-class mail,
//! and write-back work is short-circuited by account capabilities.

use std::sync::{Arc, Mutex};

use chrono::{Duration, TimeZone, Utc};
use rusqlite::{Connection, params};
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use super::messages::SyncTarget;
use super::*;
use crate::{
    accounts::{AccountService, backend::MailBackend, sync_plan::tests::config},
    imap::FolderStatus,
    mail::{ArchiveScope, EmailListQuery, FolderRole, render::Rendered},
    secrets::test_support::MemorySecrets,
    storage::moves::MoveMode,
    sync::{folders::FolderRecord, headers::MessageRecord, writeback::RoundEnd},
};

const INBOX: &str = "INBOX";
const TRASH: &str = "Trash";
const SENT: &str = "Sent";
const PROJECTS: &str = "Projects";
const WINDOW_START: &str = "2026-09-01";
const INBOX_GENERATION: u32 = 10;

struct Fixture {
    _directory: TempDir,
    service: AccountService,
    db: Connection,
    account_id: String,
    source_id: String,
    inbox_id: String,
    trash_id: String,
    sent_id: String,
    projects_id: String,
}

fn folder(name: &str, role: FolderRole, unseen: u32, messages: u32) -> FolderRecord {
    FolderRecord {
        remote_name: name.into(),
        parent_remote_name: None,
        name: name.into(),
        delimiter: Some("/".into()),
        role,
        selectable: true,
        attributes: vec![],
        status: Some(FolderStatus {
            messages,
            unseen,
            uid_next: Some(messages + 1),
            uid_validity: Some(if role == FolderRole::Trash {
                0
            } else {
                INBOX_GENERATION
            }),
            highest_modseq: None,
        }),
    }
}

fn record(uid: u32, subject: &str, from: &str, is_read: bool) -> MessageRecord {
    MessageRecord {
        uid,
        message_id_header: Some(format!("{subject}@example.test")),
        original_message_id: None,
        provider_identity: None,
        sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
        in_reply_to: None,
        references_header: None,
        subject: subject.into(),
        from_name: None,
        from_address: from.into(),
        to_addresses: vec![],
        cc_addresses: vec![],
        reply_to_addresses: vec![],
        received_at: format!("2026-10-18T09:00:{:02}.000Z", uid % 60),
        sent_at: None,
        size: Some(400),
        is_read,
        is_flagged: false,
        flags: vec![],
        has_attachment: false,
        detected_category: crate::mail::MailCategory::personal(),
        is_code_candidate: false,
        list_unsubscribe: None,
        list_unsubscribe_post: None,
    }
}

fn folder_id(db: &Connection, name: &str) -> String {
    db.query_row(
        "SELECT id FROM folders WHERE remote_name = ?1",
        [name],
        |row| row.get(0),
    )
    .unwrap()
}

fn setup() -> Fixture {
    let directory = TempDir::new().unwrap();
    let mut service =
        AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
    let account = service
        .create(
            serde_json::from_value(json!({
                "requestId": Uuid::new_v4().to_string(),
                "config": config(json!({ "kind": "direct" })),
            }))
            .unwrap(),
        )
        .unwrap();
    service
        .store_folders(
            &account.id,
            &account.mailbox_source_id,
            &[
                folder(INBOX, FolderRole::Inbox, 1, 2),
                folder(PROJECTS, FolderRole::Other, 1, 1),
                folder(SENT, FolderRole::Sent, 0, 1),
                folder(TRASH, FolderRole::Trash, 0, 0),
            ],
        )
        .unwrap();
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let inbox_id = folder_id(&db, INBOX);
    let projects_id = folder_id(&db, PROJECTS);
    let sent_id = folder_id(&db, SENT);
    let trash_id = folder_id(&db, TRASH);
    let target = |folder_id: String| SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id,
        uid_validity: INBOX_GENERATION,
    };
    for (folder_id, records) in [
        (
            inbox_id.clone(),
            vec![
                record(1, "inbox-unread", "sender@example.test", false),
                record(2, "inbox-read", "sender@example.test", true),
            ],
        ),
        (
            projects_id.clone(),
            vec![record(1, "project-unread", "sender@example.test", false)],
        ),
        (
            sent_id.clone(),
            vec![record(1, "sent-one", "suggested@example.test", true)],
        ),
    ] {
        let target = target(folder_id);
        assert!(
            service
                .ensure_generation(&target, WINDOW_START)
                .unwrap()
                .is_some()
        );
        assert!(
            service
                .store_message_batch(&target, &records, records.len() as u32)
                .unwrap()
                .is_some()
        );
    }
    Fixture {
        _directory: directory,
        service,
        db,
        account_id: account.id,
        source_id: account.mailbox_source_id,
        inbox_id,
        trash_id,
        sent_id,
        projects_id,
    }
}

/// Phase 1 models a local container as `Local` capabilities while the legacy
/// column still says `imapSmtp`, and removes every sync cursor.
fn make_local(fixture: &mut Fixture) {
    fixture
        .service
        .set_test_backend(&fixture.account_id, MailBackend::Local);
    fixture
        .db
        .execute("DELETE FROM folder_sync_cursors", [])
        .unwrap();
}

fn message_id(db: &Connection, folder_id: &str, uid: u32) -> String {
    db.query_row(
        "SELECT id FROM messages WHERE folder_id = ?1 AND uid = ?2",
        params![folder_id, uid],
        |row| row.get(0),
    )
    .unwrap()
}

fn inbox_query() -> EmailListQuery {
    EmailListQuery {
        folder_role: Some(FolderRole::Inbox),
        ..Default::default()
    }
}

fn inbox_subjects(service: &AccountService) -> Vec<String> {
    service
        .list_emails(&inbox_query())
        .unwrap()
        .items
        .into_iter()
        .map(|item| item.subject)
        .collect()
}

fn folder_counts(db: &Connection, folder_id: &str) -> (i64, i64) {
    db.query_row(
        "SELECT unread_count, total_count FROM folders WHERE id = ?1",
        [folder_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

fn flag_rows(db: &Connection) -> u32 {
    db.query_row("SELECT COUNT(*) FROM flag_changes", [], |row| row.get(0))
        .unwrap()
}

fn deletion_rows(db: &Connection) -> u32 {
    db.query_row("SELECT COUNT(*) FROM message_deletions", [], |row| {
        row.get(0)
    })
    .unwrap()
}

fn cache_body(service: &mut AccountService, id: &str, text: &str) {
    let identity = service.body_identity(id).unwrap();
    assert!(service.body_begin(&identity).unwrap());
    let raw = format!("Subject: {id}\r\n\r\n{text}");
    let blob = service.body_blobs().put(raw.as_bytes()).unwrap();
    let rendered = Rendered {
        plain_text: Some(text.into()),
        sanitized_html: Some(format!("<p>{text}</p>")),
        links: vec![],
        remote_images_blocked: 0,
        truncated: false,
        parts: vec![],
        list_unsubscribe: None,
        list_unsubscribe_post: false,
    };
    assert!(service.body_commit(&identity, &blob, &rendered).unwrap());
}

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, 31, 12, 0, 0).unwrap()
}

#[test]
fn uidvalidity_reset_atomically_stales_old_generation_across_every_read() {
    let mut f = setup();
    let first = message_id(&f.db, &f.inbox_id, 1);
    let second = message_id(&f.db, &f.inbox_id, 2);
    cache_body(&mut f.service, &second, "cached generation body");
    f.service
        .set_contact_aggregation("sender@example.test", true)
        .unwrap();
    assert_eq!(
        f.service
            .overview_new_mail(&Default::default(), "2026-01-01T00:00:00.000Z", 10)
            .unwrap()
            .0
            .iter()
            .map(|(_, count)| count)
            .sum::<u32>(),
        2
    );
    f.service
        .archive_messages(std::slice::from_ref(&second))
        .unwrap();
    assert_eq!(inbox_subjects(&f.service).len(), 1);
    assert!(
        f.service
            .list_emails(&EmailListQuery {
                folder_role: Some(FolderRole::Inbox),
                archive: Some(ArchiveScope::Include),
                ..Default::default()
            })
            .unwrap()
            .items
            .len()
            == 2
    );
    assert_eq!(
        f.service
            .get_email(&second)
            .unwrap()
            .body
            .unwrap()
            .text
            .as_deref(),
        Some("cached generation body")
    );
    assert!(f.service.body_identity(&second).is_ok());
    assert_eq!(
        f.service
            .overview_new_mail(&Default::default(), "2026-01-01T00:00:00.000Z", 10)
            .unwrap()
            .0
            .iter()
            .map(|(_, count)| count)
            .sum::<u32>(),
        1
    );
    assert_eq!(
        f.service.list_contact_aggregations().unwrap()[0].message_count,
        3
    );
    let search_docs: u32 =
        f.db.query_row(
            "SELECT COUNT(*) FROM search_docs WHERE email_id = ?1",
            [&second],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(search_docs, 1);

    // A failure halfway through the generation switch rolls the whole
    // transaction back: rows, cursor and search index stay as they were.
    f.db.execute_batch(
        "CREATE TRIGGER reject_stale BEFORE UPDATE OF remote_state ON messages
         WHEN NEW.remote_state = 'stale' BEGIN SELECT RAISE(ABORT, 'atomicity test'); END;",
    )
    .unwrap();
    let next = SyncTarget {
        account_id: f.account_id.clone(),
        mailbox_source_id: f.source_id.clone(),
        folder_id: f.inbox_id.clone(),
        uid_validity: INBOX_GENERATION + 1,
    };
    assert!(f.service.ensure_generation(&next, WINDOW_START).is_err());
    assert_eq!(inbox_subjects(&f.service).len(), 1);
    assert_eq!(
        f.db.query_row(
            "SELECT uid_validity FROM folder_sync_cursors WHERE folder_id = ?1",
            [&f.inbox_id],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        INBOX_GENERATION
    );
    assert_eq!(
        f.db.query_row(
            "SELECT COUNT(*) FROM search_docs WHERE email_id = ?1",
            [&second],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        1
    );
    f.db.execute_batch("DROP TRIGGER reject_stale").unwrap();

    assert!(
        f.service
            .ensure_generation(&next, WINDOW_START)
            .unwrap()
            .unwrap()
            .created
    );
    assert_eq!(
        f.db.query_row(
            "SELECT COUNT(*) FROM messages WHERE folder_id = ?1 AND remote_state = 'stale'",
            [&f.inbox_id],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        2
    );
    assert_eq!(
        f.db.query_row(
            "SELECT COUNT(*) FROM search_docs WHERE email_id IN (?1, ?2)",
            params![first, second],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        0
    );
    assert_eq!(inbox_subjects(&f.service), Vec::<String>::new());
    assert!(
        f.service
            .list_emails(&EmailListQuery {
                text: Some("cached".into()),
                ..Default::default()
            })
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        f.service.get_email(&first).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        f.service.get_email(&second).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        f.service.mail_conversation(&first).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        f.service
            .conversation_page(&first, None, 50)
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert!(
        f.service
            .overview_new_mail(&Default::default(), "2026-01-01T00:00:00.000Z", 10)
            .unwrap()
            .0
            .is_empty()
    );
    // Only the other folder's message remains.
    assert_eq!(
        f.service.list_contact_aggregations().unwrap()[0].message_count,
        1
    );
    assert_eq!(
        f.service.body_identity(&second).unwrap_err().code,
        ErrorCode::NotFound
    );

    // Even with the cursor row gone entirely, only the row state decides.
    f.db.execute(
        "DELETE FROM folder_sync_cursors WHERE folder_id = ?1",
        [&f.inbox_id],
    )
    .unwrap();
    assert_eq!(inbox_subjects(&f.service), Vec::<String>::new());
    assert_eq!(
        f.service.get_email(&first).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(
        f.service
            .overview_new_mail(&Default::default(), "2026-01-01T00:00:00.000Z", 10)
            .unwrap()
            .0
            .is_empty()
    );
    assert_eq!(
        f.service.list_contact_aggregations().unwrap()[0].message_count,
        1
    );
}

#[test]
fn cursorless_local_mail_is_readable_archivable_and_complete() {
    let mut f = setup();
    let first = message_id(&f.db, &f.inbox_id, 1);
    let second = message_id(&f.db, &f.inbox_id, 2);
    cache_body(&mut f.service, &second, "cursorless body");
    make_local(&mut f);

    let page = f.service.list_emails(&inbox_query()).unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.coverage.headers_complete);
    assert!(!page.coverage.window_capped);
    assert!(page.coverage.history_reached_end);
    assert_eq!(page.coverage.synced_after, None);

    let conversation = f.service.mail_conversation(&first).unwrap();
    assert!(!conversation.possibly_incomplete);
    assert!(!conversation.messages.is_empty());
    assert!(
        !f.service
            .conversation_page(&first, None, 50)
            .unwrap()
            .possibly_incomplete
    );

    let detail = f.service.get_email(&second).unwrap();
    assert_eq!(
        detail.body.as_ref().unwrap().text.as_deref(),
        Some("cursorless body")
    );
    let identity = f.service.body_identity(&second).unwrap();
    assert_eq!(
        f.service
            .body_cache(&identity)
            .unwrap()
            .unwrap()
            .rendered
            .plain_text
            .as_deref(),
        Some("cursorless body")
    );

    f.service
        .set_contact_aggregation("sender@example.test", true)
        .unwrap();
    assert_eq!(
        f.service.list_contact_aggregations().unwrap()[0].message_count,
        3
    );
    assert_eq!(
        f.service
            .overview_new_mail(&Default::default(), "2026-01-01T00:00:00.000Z", 10)
            .unwrap()
            .0
            .iter()
            .map(|(_, count)| count)
            .sum::<u32>(),
        2
    );
    let suggestions = f.service.identities_suggestions().unwrap();
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].address, "suggested@example.test");
    assert_eq!(suggestions[0].count, 1);

    f.service
        .archive_messages(std::slice::from_ref(&first))
        .unwrap();
    assert_eq!(inbox_subjects(&f.service), vec!["inbox-read".to_owned()]);
    let archived = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            archive: Some(ArchiveScope::Only),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(archived.items.len(), 1);
    assert_eq!(archived.items[0].id, first);
    f.service
        .unarchive_messages(std::slice::from_ref(&first))
        .unwrap();
    assert_eq!(inbox_subjects(&f.service).len(), 2);
}

#[test]
fn local_flags_never_queue_writes_and_keep_unread_counts() {
    let mut f = setup();
    make_local(&mut f);
    let id = message_id(&f.db, &f.inbox_id, 1);
    assert_eq!(folder_counts(&f.db, &f.inbox_id), (1, 2));
    // Local folders own their count even before any STATUS observation.
    f.db.execute(
        "UPDATE folders SET synced_at = '' WHERE id = ?1",
        [&f.inbox_id],
    )
    .unwrap();

    assert_eq!(
        f.service.set_message_flag(&id, Flag::Seen, true).unwrap(),
        LocalChange::LocalOnly
    );
    assert_eq!(folder_counts(&f.db, &f.inbox_id).0, 0);
    assert_eq!(flag_rows(&f.db), 0);
    assert!(
        f.service
            .pending_flag_changes(&f.account_id, 10)
            .unwrap()
            .is_empty()
    );

    assert_eq!(
        f.service.set_message_flag(&id, Flag::Seen, false).unwrap(),
        LocalChange::LocalOnly
    );
    assert_eq!(folder_counts(&f.db, &f.inbox_id).0, 1);
    assert_eq!(flag_rows(&f.db), 0);

    assert_eq!(
        f.service
            .set_message_flag(&id, Flag::Flagged, true)
            .unwrap(),
        LocalChange::LocalOnly
    );
    assert_eq!(folder_counts(&f.db, &f.inbox_id).0, 1);
    assert_eq!(flag_rows(&f.db), 0);
    let starred = f
        .service
        .list_emails(&EmailListQuery {
            starred: Some(true),
            ..Default::default()
        })
        .unwrap();
    assert!(starred.items.iter().any(|item| item.id == id));
}

#[test]
fn local_accounts_refuse_server_moves_while_exchange_schedules_them() {
    let mut f = setup();
    let id = message_id(&f.db, &f.inbox_id, 1);
    f.service
        .set_test_backend(&f.account_id, MailBackend::Local);
    assert_eq!(
        f.service
            .schedule_move(
                std::slice::from_ref(&id),
                &f.projects_id,
                MoveMode::All,
                now(),
                Duration::zero(),
            )
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
    f.service.set_test_backend(&f.account_id, MailBackend::Ews);
    let scheduled = f
        .service
        .schedule_move(
            std::slice::from_ref(&id),
            &f.projects_id,
            MoveMode::All,
            now(),
            Duration::zero(),
        )
        .unwrap();
    assert!(!scheduled.immediate);
}

#[test]
fn local_deletion_undo_and_cursorless_trash_move_preserve_ids_and_uids() {
    let mut f = setup();
    let inbox_first = message_id(&f.db, &f.inbox_id, 1);
    let project_first = message_id(&f.db, &f.projects_id, 1);
    cache_body(&mut f.service, &inbox_first, "deleted later");
    make_local(&mut f);
    // Local folders and Trash keep authoritative counts without any server
    // STATUS observation.
    f.db.execute(
        "UPDATE folders SET synced_at = '' WHERE id IN (?1, ?2, ?3)",
        params![&f.inbox_id, &f.projects_id, &f.trash_id],
    )
    .unwrap();
    f.service
        .set_contact_aggregation("sender@example.test", true)
        .unwrap();
    assert_eq!(
        f.service.list_contact_aggregations().unwrap()[0].message_count,
        3
    );

    let scheduled = f
        .service
        .schedule_deletion(
            std::slice::from_ref(&inbox_first),
            false,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    assert_eq!(inbox_subjects(&f.service), vec!["inbox-read".to_owned()]);
    assert_eq!(folder_counts(&f.db, &f.inbox_id), (0, 2));
    f.service.cancel_deletion(&scheduled.batch_id).unwrap();
    assert_eq!(inbox_subjects(&f.service).len(), 2);
    assert_eq!(folder_counts(&f.db, &f.inbox_id), (1, 2));

    f.service
        .archive_messages(std::slice::from_ref(&inbox_first))
        .unwrap();
    assert_eq!(
        f.db.query_row("SELECT COUNT(*) FROM message_archives", [], |row| {
            row.get::<_, u32>(0)
        })
        .unwrap(),
        1
    );
    f.service
        .schedule_deletion(
            std::slice::from_ref(&inbox_first),
            false,
            now(),
            Duration::zero(),
        )
        .unwrap();
    let later = now() + Duration::seconds(1);
    let (due, abandoned) = f.service.claim_due_deletions(&f.account_id, later).unwrap();
    assert_eq!(due.len(), 1, "cursorless rows stay claimable");
    assert_eq!(
        abandoned, 0,
        "cursorless local deletions are never abandoned"
    );
    assert_eq!(deletion_rows(&f.db), 1);
    assert_eq!(inbox_subjects(&f.service), vec!["inbox-read".to_owned()]);

    let report = f
        .service
        .execute_local_deletions(&f.account_id, later)
        .unwrap();
    assert_eq!(report.moved_to_trash, 1);
    assert_eq!(report.deleted, 0);
    assert_eq!(report.abandoned, 0);
    assert_eq!(deletion_rows(&f.db), 0);
    assert_eq!(flag_rows(&f.db), 0);
    let moved =
        f.db.query_row(
            "SELECT folder_id, uid_validity, uid, remote_state FROM messages WHERE id = ?1",
            [&inbox_first],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, u32>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(moved, (f.trash_id.clone(), 1, 1, "present".into()));
    assert_eq!(folder_counts(&f.db, &f.inbox_id), (0, 1));
    assert_eq!(folder_counts(&f.db, &f.trash_id), (1, 1));
    assert_eq!(
        f.db.query_row("SELECT COUNT(*) FROM message_archives", [], |row| {
            row.get::<_, u32>(0)
        })
        .unwrap(),
        0
    );
    assert_eq!(
        f.service.list_contact_aggregations().unwrap()[0].message_count,
        2
    );

    // A second folder's uid 1 must not collide in Trash.
    f.service
        .schedule_deletion(
            std::slice::from_ref(&project_first),
            false,
            now(),
            Duration::zero(),
        )
        .unwrap();
    let report = f
        .service
        .execute_local_deletions(&f.account_id, later)
        .unwrap();
    assert_eq!(report.moved_to_trash, 1);
    let second_uid: (String, u32, u32) =
        f.db.query_row(
            "SELECT folder_id, uid_validity, uid FROM messages WHERE id = ?1",
            [&project_first],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(second_uid, (f.trash_id.clone(), 1, 2));
    assert_ne!(moved.2, second_uid.2);

    // Deleting from Trash is permanent; the search entry and row visibility
    // must go with it, while the other message stays.
    assert_eq!(folder_counts(&f.db, &f.trash_id), (2, 2));
    let scheduled = f
        .service
        .schedule_deletion(
            std::slice::from_ref(&inbox_first),
            true,
            now(),
            Duration::zero(),
        )
        .unwrap();
    assert!(scheduled.permanent);
    let report = f
        .service
        .execute_local_deletions(&f.account_id, later)
        .unwrap();
    assert_eq!(report.deleted, 1);
    assert_eq!(
        f.db.query_row(
            "SELECT remote_state FROM messages WHERE id = ?1",
            [&inbox_first],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "deleted"
    );
    assert_eq!(
        f.db.query_row(
            "SELECT COUNT(*) FROM search_docs WHERE email_id = ?1",
            [&inbox_first],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        0
    );
    assert_eq!(deletion_rows(&f.db), 0);
    assert_eq!(folder_counts(&f.db, &f.trash_id), (1, 1));
    let trash = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Trash),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(trash.items.len(), 1);
    assert_eq!(trash.items[0].id, project_first);
}

#[tokio::test]
async fn local_writeback_round_consumes_deletions_without_a_remote_plan() {
    let mut f = setup();
    make_local(&mut f);
    let id = message_id(&f.db, &f.inbox_id, 1);
    f.service
        .schedule_deletion(std::slice::from_ref(&id), false, now(), Duration::zero())
        .unwrap();
    let service = Arc::new(Mutex::new(f.service));
    let account_id = f.account_id.clone();
    let end = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        crate::sync::writeback::run_round(&service, &account_id),
    )
    .await
    .expect("local write-back must not wait for a network plan");
    match end {
        RoundEnd::Done(report) => assert_eq!(report.deleted, 1),
        other => panic!("unexpected round end: {other:?}"),
    }
    let service = crate::accounts::lock_service(&service);
    assert!(service.get_email(&id).is_ok());
    assert_eq!(
        service
            .list_emails(&EmailListQuery {
                folder_role: Some(FolderRole::Trash),
                ..Default::default()
            })
            .unwrap()
            .items
            .len(),
        1
    );
    drop(service);
    let (folder, state): (String, String) =
        f.db.query_row(
            "SELECT folder_id, remote_state FROM messages WHERE id = ?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(folder, f.trash_id);
    assert_eq!(state, "present");
}

#[test]
fn local_deletion_gives_back_when_its_source_or_trash_disappears() {
    let mut f = setup();
    make_local(&mut f);
    let id = message_id(&f.db, &f.inbox_id, 1);
    f.db.execute(
        "UPDATE folders SET synced_at = '' WHERE id = ?1",
        [&f.inbox_id],
    )
    .unwrap();
    f.service
        .schedule_deletion(std::slice::from_ref(&id), false, now(), Duration::zero())
        .unwrap();
    assert_eq!(folder_counts(&f.db, &f.inbox_id), (0, 2));
    f.db.execute(
        "UPDATE folders SET selectable = 0 WHERE id = ?1",
        [&f.inbox_id],
    )
    .unwrap();
    let later = now() + Duration::seconds(1);
    let (due, abandoned) = f.service.claim_due_deletions(&f.account_id, later).unwrap();
    assert!(due.is_empty());
    assert_eq!(abandoned, 1);
    assert_eq!(deletion_rows(&f.db), 0);
    assert_eq!(folder_counts(&f.db, &f.inbox_id), (1, 2));
    f.db.execute(
        "UPDATE folders SET selectable = 1 WHERE id = ?1",
        [&f.inbox_id],
    )
    .unwrap();
    assert_eq!(inbox_subjects(&f.service).len(), 2);

    // A vanished Trash is equally a give-back, not an abandoned local delete.
    f.service
        .schedule_deletion(std::slice::from_ref(&id), false, now(), Duration::zero())
        .unwrap();
    f.db.execute(
        "UPDATE folders SET selectable = 0 WHERE id = ?1",
        [&f.trash_id],
    )
    .unwrap();
    let (due, abandoned) = f.service.claim_due_deletions(&f.account_id, later).unwrap();
    assert!(due.is_empty());
    assert_eq!(abandoned, 1);
    assert_eq!(deletion_rows(&f.db), 0);
    assert_eq!(folder_counts(&f.db, &f.inbox_id), (1, 2));
}

#[test]
fn accounts_without_inbox_or_backfill_do_not_block_overview_history() {
    let mut f = setup();
    f.db.execute(
        "UPDATE folder_sync_cursors SET backfill_done = 1, history_complete = 1,
                window_capped = 0, window_start = '2026-01-01'",
        [],
    )
    .unwrap();
    assert!(
        f.service
            .overview_history_complete(&Default::default(), "2026-06-01")
            .unwrap()
    );

    // A cursorless, inbox-less local container must not turn the answer false.
    let local_account = Uuid::new_v4().to_string();
    let local_source = Uuid::new_v4().to_string();
    f.db.execute(
        "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
         VALUES (?1, 1, 'Local', 'local@example.invalid', ?2, '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
        params![local_account, local_source],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role,
         selectable, attributes, unread_count, total_count, uid_validity, synced_at)
         VALUES (?1, ?2, ?3, 'Trash', 'Trash', 'trash', 1, '[]', 0, 0, 0, '')",
        params![Uuid::new_v4().to_string(), local_account, local_source],
    )
    .unwrap();
    f.service
        .set_test_backend(&local_account, MailBackend::Local);
    assert!(
        f.service
            .overview_history_complete(&Default::default(), "2026-06-01")
            .unwrap()
    );

    // A POP3-like account also syncs but never backfills: its cursorless
    // inbox is inherently complete.
    let pop_account = Uuid::new_v4().to_string();
    let pop_source = Uuid::new_v4().to_string();
    f.db.execute(
        "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
         VALUES (?1, 1, 'POP', 'pop@example.invalid', ?2, '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
        params![pop_account, pop_source],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role,
         selectable, attributes, unread_count, total_count, uid_validity, synced_at)
         VALUES (?1, ?2, ?3, 'INBOX', 'INBOX', 'inbox', 1, '[]', 0, 0, 0, '')",
        params![Uuid::new_v4().to_string(), pop_account, pop_source],
    )
    .unwrap();
    f.service
        .set_test_capabilities(&pop_account, MailBackend::Pop3.capabilities());
    assert!(
        f.service
            .overview_history_complete(&Default::default(), "2026-06-01")
            .unwrap()
    );

    // A synced, backfilling account still decides the answer.
    f.db.execute(
        "UPDATE folder_sync_cursors SET history_complete = 0
         WHERE folder_id = ?1",
        [&f.sent_id],
    )
    .unwrap();
    assert!(
        !f.service
            .overview_history_complete(&Default::default(), "2026-06-01")
            .unwrap()
    );
}

#[test]
fn an_empty_store_is_incomplete_but_a_lone_local_container_is_complete() {
    let directory = TempDir::new().unwrap();
    let mut service =
        AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
    assert!(
        !service
            .overview_history_complete(&Default::default(), "2026-06-01")
            .unwrap()
    );

    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let account = Uuid::new_v4().to_string();
    let source = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
         VALUES (?1, 1, 'Local', 'local@example.invalid', ?2, '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
        params![account, source],
    )
    .unwrap();
    service.set_test_backend(&account, MailBackend::Local);
    assert!(
        service
            .overview_history_complete(&Default::default(), "2026-06-01")
            .unwrap()
    );
}
