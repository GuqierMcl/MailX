use std::sync::Arc;

use chrono::{Duration, TimeZone, Utc};
use rusqlite::{Connection, params};
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use super::MoveLanding;
use crate::{
    accounts::{AccountService, sync_plan::tests::config},
    error::ErrorCode,
    imap::FolderStatus,
    mail::{EmailListQuery, FolderRole},
    secrets::test_support::MemorySecrets,
    storage::messages::SyncTarget,
    sync::{folders::FolderRecord, headers::MessageRecord},
};

struct Fixture {
    service: AccountService,
    db: Connection,
    inbox: SyncTarget,
    work: SyncTarget,
    drafts: String,
    _directory: TempDir,
}

fn folder(name: &str, role: FolderRole) -> FolderRecord {
    FolderRecord {
        remote_name: name.into(),
        parent_remote_name: None,
        name: name.into(),
        delimiter: Some("/".into()),
        role,
        selectable: true,
        attributes: vec![],
        status: Some(FolderStatus {
            messages: 10,
            unseen: 0,
            uid_next: Some(100),
            uid_validity: Some(10),
        }),
    }
}

fn record(uid: u32, is_read: bool) -> MessageRecord {
    MessageRecord {
        uid,
        message_id_header: Some(format!("message-{uid}@example.test")),
        original_message_id: None,
        sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
        in_reply_to: None,
        references_header: None,
        subject: format!("Subject {uid}"),
        from_name: None,
        from_address: "sender@example.test".into(),
        to_addresses: vec![],
        cc_addresses: vec![],
        reply_to_addresses: vec![],
        received_at: "2026-10-18T09:00:00.000Z".into(),
        sent_at: None,
        size: Some(400),
        is_read,
        is_flagged: false,
        flags: vec![],
        has_attachment: false,
    }
}

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, 31, 12, 0, 0).unwrap()
}

fn setup() -> Fixture {
    let directory = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(directory.path(), secrets).unwrap();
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
                folder("INBOX", FolderRole::Inbox),
                folder("Work", FolderRole::Other),
                folder("Drafts", FolderRole::Drafts),
            ],
        )
        .unwrap();
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let folder_id = |name: &str| -> String {
        db.query_row(
            "SELECT id FROM folders WHERE remote_name = ?1",
            [name],
            |row| row.get(0),
        )
        .unwrap()
    };
    let target = |folder_id: String, uid_validity| SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id,
        uid_validity,
    };
    let inbox = target(folder_id("INBOX"), 10);
    let work = target(folder_id("Work"), 20);
    let drafts = folder_id("Drafts");
    service.ensure_generation(&inbox, "2026-09-18").unwrap();
    service
        .store_message_batch(
            &inbox,
            &[record(1, false), record(2, true), record(3, false)],
            3,
        )
        .unwrap();
    service.ensure_generation(&work, "2026-09-18").unwrap();
    service
        .store_message_batch(&work, &[record(50, true)], 50)
        .unwrap();
    db.execute(
        "UPDATE folders SET unread_count = 2, synced_at = '2026-10-31T00:00:00.000Z' WHERE id = ?1",
        [&inbox.folder_id],
    )
    .unwrap();
    db.execute(
        "UPDATE folders SET unread_count = 0, synced_at = '2026-10-31T00:00:00.000Z' WHERE id = ?1",
        [&work.folder_id],
    )
    .unwrap();
    Fixture {
        service,
        db,
        inbox,
        work,
        drafts,
        _directory: directory,
    }
}

fn id(f: &Fixture, folder: &SyncTarget, uid: u32) -> String {
    f.db.query_row(
        "SELECT id FROM messages WHERE folder_id = ?1 AND uid = ?2",
        params![folder.folder_id, uid],
        |row| row.get(0),
    )
    .unwrap()
}

fn listed(f: &Fixture, folder: &SyncTarget) -> Vec<String> {
    let mut subjects: Vec<String> = f
        .service
        .list_emails(&EmailListQuery {
            folder_id: Some(folder.folder_id.clone()),
            ..Default::default()
        })
        .unwrap()
        .items
        .into_iter()
        .map(|email| email.subject)
        .collect();
    subjects.sort();
    subjects
}

fn unread(f: &Fixture, folder: &SyncTarget) -> i64 {
    f.db.query_row(
        "SELECT unread_count FROM folders WHERE id = ?1",
        [&folder.folder_id],
        |row| row.get(0),
    )
    .unwrap()
}

fn schedule(f: &mut Fixture, ids: &[String], target: &str) -> super::ScheduledMove {
    f.service
        .schedule_move(
            ids,
            target,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap()
}

fn claim(f: &mut Fixture) -> Vec<super::PendingMove> {
    let account = f.inbox.account_id.clone();
    let (due, abandoned) = f
        .service
        .claim_due_moves(&account, now() + Duration::seconds(6))
        .unwrap();
    assert_eq!(abandoned, 0);
    due
}

#[test]
fn a_move_shows_the_message_in_the_target_at_once_and_carries_its_unread_number() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    let target = f.work.folder_id.clone();
    let scheduled = schedule(&mut f, std::slice::from_ref(&first), &target);
    assert_eq!(scheduled.due_at, now() + Duration::seconds(5));
    assert!(scheduled.skipped_ids.is_empty());
    assert_eq!(listed(&f, &f.inbox), ["Subject 2", "Subject 3"]);
    assert_eq!(listed(&f, &f.work), ["Subject 1", "Subject 50"]);
    assert_eq!((unread(&f, &f.inbox), unread(&f, &f.work)), (1, 1));
    // Opening it by id still works and names the folder it shows in.
    let detail = f.service.get_email(&first).unwrap();
    assert_eq!(detail.summary.folder_id, f.work.folder_id);
    // Selecting everything in the target picks it up as well.
    let selection = f
        .service
        .select_emails(&EmailListQuery {
            folder_id: Some(f.work.folder_id.clone()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(selection.items.len(), 2);
    assert!(
        selection
            .items
            .iter()
            .any(|item| item.id == first && item.folder_id == f.work.folder_id)
    );
}

#[test]
fn undo_before_the_worker_starts_puts_everything_back() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    let target = f.work.folder_id.clone();
    let scheduled = schedule(&mut f, std::slice::from_ref(&first), &target);
    f.service.cancel_move(&scheduled.batch_id).unwrap();
    assert_eq!(
        listed(&f, &f.inbox),
        ["Subject 1", "Subject 2", "Subject 3"]
    );
    assert_eq!(listed(&f, &f.work), ["Subject 50"]);
    assert_eq!((unread(&f, &f.inbox), unread(&f, &f.work)), (2, 0));
    assert_eq!(
        f.service.cancel_move(&scheduled.batch_id).unwrap_err().code,
        ErrorCode::NotFound
    );
}

#[test]
fn undo_is_refused_once_the_worker_claimed_the_batch() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    let target = f.work.folder_id.clone();
    let scheduled = schedule(&mut f, &[first], &target);
    let due = claim(&mut f);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].folder_remote_name, "INBOX");
    assert_eq!(due[0].target_remote_name, "Work");
    assert_eq!(
        due[0].message_id_header.as_deref(),
        Some("message-1@example.test")
    );
    assert_eq!(
        f.service.cancel_move(&scheduled.batch_id).unwrap_err().code,
        ErrorCode::AlreadyMoving
    );
}

#[test]
fn requests_that_cannot_be_moved_are_refused_or_skipped() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    let second = id(&f, &f.inbox.clone(), 2);
    let inbox = f.inbox.folder_id.clone();
    let work = f.work.folder_id.clone();
    let drafts = f.drafts.clone();
    let refuse = |f: &mut Fixture, ids: &[String], target: &str| {
        f.service
            .schedule_move(
                ids,
                target,
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap_err()
            .code
    };
    assert_eq!(refuse(&mut f, &[], &work), ErrorCode::Validation);
    assert_eq!(
        refuse(&mut f, std::slice::from_ref(&first), &inbox),
        ErrorCode::Validation
    );
    assert_eq!(
        refuse(&mut f, std::slice::from_ref(&first), &drafts),
        ErrorCode::Validation
    );
    assert_eq!(
        refuse(&mut f, std::slice::from_ref(&first), "missing"),
        ErrorCode::NotFound
    );
    assert_eq!(
        refuse(&mut f, &["missing".into()], &work),
        ErrorCode::NotFound
    );
    // Nothing above changed anything.
    assert_eq!(listed(&f, &f.inbox).len(), 3);

    // A message already moving cannot be moved or deleted again.
    schedule(&mut f, std::slice::from_ref(&first), &work);
    assert_eq!(
        refuse(&mut f, std::slice::from_ref(&first), &inbox),
        ErrorCode::NotFound
    );
    assert_eq!(
        f.service
            .schedule_deletion(
                std::slice::from_ref(&first),
                true,
                now(),
                Duration::seconds(5)
            )
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );

    // `partial` skips what cannot be moved and moves the rest.
    let partial = f
        .service
        .schedule_move(
            &[first.clone(), second.clone()],
            &work,
            super::MoveMode::Partial,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    assert_eq!(partial.skipped_ids, [first]);
    assert_eq!(listed(&f, &f.inbox), ["Subject 3"]);
}

#[test]
fn a_landed_move_keeps_the_local_id_and_replaces_a_copy_sync_stored_first() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    f.db.execute(
        "UPDATE messages SET body_state = 'ready', preview = 'Cached preview' WHERE id = ?1",
        [&first],
    )
    .unwrap();
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    claim(&mut f);
    // The header sync of the target already found the moved copy at UID 51.
    let work = f.work.clone();
    f.service
        .store_message_batch(&work, &[record(51, false)], 51)
        .unwrap();
    f.service
        .finish_moves(
            &[MoveLanding {
                message_id: first.clone(),
                uid_validity: 20,
                uid: 51,
            }],
            &[],
        )
        .unwrap();
    let (folder, validity, uid, preview): (String, u32, u32, String) =
        f.db.query_row(
            "SELECT folder_id, uid_validity, uid, preview FROM messages WHERE id = ?1",
            [&first],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!((folder, validity, uid), (f.work.folder_id.clone(), 20, 51));
    assert_eq!(preview, "Cached preview");
    let copies: i64 =
        f.db.query_row(
            "SELECT COUNT(*) FROM messages WHERE folder_id = ?1 AND uid = 51",
            [&f.work.folder_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(copies, 1);
    assert_eq!(listed(&f, &f.work), ["Subject 1", "Subject 50"]);
    let moving: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_moves", [], |row| row.get(0))
            .unwrap();
    assert_eq!(moving, 0);
}

#[test]
fn a_move_without_a_known_place_or_in_another_generation_becomes_a_tombstone() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    let third = id(&f, &f.inbox.clone(), 3);
    let target = f.work.folder_id.clone();
    schedule(&mut f, &[first.clone(), third.clone()], &target);
    claim(&mut f);
    f.service
        .finish_moves(
            &[MoveLanding {
                message_id: third.clone(),
                uid_validity: 99,
                uid: 7,
            }],
            std::slice::from_ref(&first),
        )
        .unwrap();
    for message in [&first, &third] {
        let state: String =
            f.db.query_row(
                "SELECT remote_state FROM messages WHERE id = ?1",
                [message],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(state, "deleted");
    }
    assert_eq!(listed(&f, &f.inbox), ["Subject 2"]);
    assert_eq!(listed(&f, &f.work), ["Subject 50"]);
}

#[test]
fn refused_moves_are_given_back_after_the_limit_and_impossible_ones_at_once() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    let second = id(&f, &f.inbox.clone(), 2);
    let target = f.work.folder_id.clone();
    schedule(&mut f, &[first.clone(), second.clone()], &target);
    claim(&mut f);
    for _ in 1..super::MAX_MOVE_ATTEMPTS {
        assert_eq!(
            f.service
                .move_attempt_failed(std::slice::from_ref(&first))
                .unwrap(),
            0
        );
    }
    assert_eq!(
        f.service
            .move_attempt_failed(std::slice::from_ref(&first))
            .unwrap(),
        1
    );
    assert_eq!(f.service.abandon_moves(&[second]).unwrap(), 1);
    assert_eq!(
        listed(&f, &f.inbox),
        ["Subject 1", "Subject 2", "Subject 3"]
    );
    assert_eq!((unread(&f, &f.inbox), unread(&f, &f.work)), (2, 0));
}

#[test]
fn the_source_sync_does_not_bury_a_message_that_is_moving() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    claim(&mut f);
    // The server already moved it; the source sync no longer sees UID 1.
    let inbox = f.inbox.clone();
    f.service.mark_deleted(&inbox, &[1]).unwrap();
    assert_eq!(listed(&f, &f.work), ["Subject 1", "Subject 50"]);
}

#[test]
fn flag_changes_wait_for_the_move_and_then_go_to_the_new_place() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    f.service
        .set_message_flag(&first, crate::storage::Flag::Seen, true)
        .unwrap();
    let account = f.inbox.account_id.clone();
    assert!(
        f.service
            .pending_flag_changes(&account, 10)
            .unwrap()
            .is_empty()
    );
    claim(&mut f);
    f.service
        .finish_moves(
            &[MoveLanding {
                message_id: first.clone(),
                uid_validity: 20,
                uid: 51,
            }],
            &[],
        )
        .unwrap();
    let pending = f.service.pending_flag_changes(&account, 10).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        (pending[0].remote_name.as_str(), pending[0].uid),
        ("Work", 51)
    );
}

#[test]
fn moving_into_the_inbox_clears_the_local_archive_mark() {
    let mut f = setup();
    let fifty = id(&f, &f.work.clone(), 50);
    f.db.execute(
        "INSERT INTO message_archives (account_id, mailbox_source_id, archive_key, archived_at)
         VALUES (?1, ?2, 'm:message-50@example.test', '2026-10-30T00:00:00.000Z')",
        params![f.inbox.account_id, f.inbox.mailbox_source_id],
    )
    .unwrap();
    let target = f.inbox.folder_id.clone();
    schedule(&mut f, &[fifty], &target);
    assert_eq!(
        listed(&f, &f.inbox),
        ["Subject 1", "Subject 2", "Subject 3", "Subject 50"]
    );
}

#[test]
fn the_next_due_time_and_the_target_snapshot_are_kept() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    let account = f.inbox.account_id.clone();
    assert_eq!(
        f.service.next_move_due(&account).unwrap(),
        Some(now() + Duration::seconds(5))
    );
    claim(&mut f);
    assert_eq!(f.service.next_move_due(&account).unwrap(), None);
    f.service
        .note_move_target(std::slice::from_ref(&first), 20, Some(51))
        .unwrap();
    // A retry keeps what the first attempt saw.
    f.service
        .note_move_target(std::slice::from_ref(&first), 20, Some(60))
        .unwrap();
    let due = claim(&mut f);
    assert_eq!(
        (due[0].target_uid_validity, due[0].target_uid_next),
        (Some(20), Some(51))
    );
}

#[test]
fn marking_read_while_moving_counts_in_the_target_and_undo_stays_balanced() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    let target = f.work.folder_id.clone();
    let scheduled = schedule(&mut f, std::slice::from_ref(&first), &target);
    assert_eq!((unread(&f, &f.inbox), unread(&f, &f.work)), (1, 1));
    f.service
        .set_message_flag(&first, crate::storage::Flag::Seen, true)
        .unwrap();
    assert_eq!((unread(&f, &f.inbox), unread(&f, &f.work)), (1, 0));
    f.service.cancel_move(&scheduled.batch_id).unwrap();
    assert_eq!((unread(&f, &f.inbox), unread(&f, &f.work)), (1, 0));
}

#[test]
fn a_copy_sync_stores_before_the_move_lands_is_not_new_mail() {
    let mut f = setup();
    let fifty = id(&f, &f.work.clone(), 50);
    f.db.execute("UPDATE messages SET is_read = 0 WHERE id = ?1", [&fifty])
        .unwrap();
    let target = f.inbox.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&fifty), &target);
    claim(&mut f);
    // The server moved it to INBOX UID 4; the inbox sync gets there first.
    let inbox = f.inbox.clone();
    let mut copy = record(50, false);
    copy.uid = 4;
    f.service.store_message_batch(&inbox, &[copy], 4).unwrap();
    let arrivals = f
        .service
        .new_arrivals(&inbox, &[4], "2000-01-01T00:00:00.000Z")
        .unwrap();
    assert!(arrivals.is_empty());
}
