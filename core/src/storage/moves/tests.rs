use std::sync::Arc;

use chrono::{Duration, TimeZone, Utc};
use rusqlite::{Connection, params};
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use super::settlement::{Decision, Outcome};
use crate::{
    accounts::{AccountService, sync_plan::tests::config},
    error::ErrorCode,
    imap::FolderStatus,
    mail::{EmailListQuery, FolderRole},
    secrets::test_support::MemorySecrets,
    storage::messages::SyncTarget,
    sync::{folders::FolderRecord, headers::MessageRecord},
};

mod landing;
mod verification;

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
            highest_modseq: None,
        }),
    }
}

fn record(uid: u32, is_read: bool) -> MessageRecord {
    MessageRecord {
        uid,
        message_id_header: Some(format!("message-{uid}@example.test")),
        original_message_id: None,
        provider_identity: None,
        server_received_at: false,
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
        detected_category: crate::mail::MailCategory::personal(),
        is_code_candidate: false,
        list_unsubscribe: None,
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
    let (due, abandoned, _) = f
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
    let mut copy = record(1, false);
    copy.uid = 51;
    f.service.store_message_batch(&f.work, &[copy], 51).unwrap();
    let row = confirmed_row(&mut f, 51);
    assert!(matches!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Confirmed(_)
    ));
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
fn a_move_without_a_known_place_or_in_another_generation_stays_isolated() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    let third = id(&f, &f.inbox.clone(), 3);
    let target = f.work.folder_id.clone();
    schedule(&mut f, &[first.clone(), third.clone()], &target);
    let mut rows = claim(&mut f);
    for row in &mut rows {
        row.target_uid_validity = Some(99);
    }
    let db = f.service.storage_mut();
    assert!(
        db.prepare_move_command(&mut rows, super::journal::Command::Move)
            .unwrap()
    );
    assert_eq!(
        db.save_move_receipts(
            &mut rows,
            &[
                super::journal::Receipt::Unknown,
                super::journal::Receipt::Target(7)
            ]
        )
        .unwrap(),
        [true, true]
    );
    assert_eq!(
        db.settle_move(
            &rows[0],
            Decision::Verify {
                reason: "no_mapping",
                pending: true,
                source_gone: false
            }
        )
        .unwrap(),
        Outcome::Pending
    );
    assert_eq!(
        db.settle_move(&rows[1], Decision::Land(7)).unwrap(),
        Outcome::Unresolved
    );
    for message in [&first, &third] {
        assert!(
            f.db.query_row(
                "SELECT id IN (SELECT message_id FROM message_move_resolutions) AND sync_link_state='detached' FROM messages WHERE id=?1",
                [message],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
        );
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
    let rows = claim(&mut f);
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&rows[1], Decision::Return)
            .unwrap(),
        Outcome::Returned
    );
    for attempt in 1..=super::MAX_MOVE_ATTEMPTS {
        let row = claim(&mut f).pop().unwrap();
        assert_eq!(
            f.service
                .storage_mut()
                .settle_move(&row, Decision::Refused)
                .unwrap(),
            if attempt == super::MAX_MOVE_ATTEMPTS {
                Outcome::Returned
            } else {
                Outcome::Retry
            }
        );
    }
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
    let row = confirmed_row(&mut f, 51);
    assert!(matches!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Confirmed(_)
    ));
    let pending = f.service.pending_flag_changes(&account, 10).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        (pending[0].remote_name.as_str(), pending[0].uid),
        ("Work", 51)
    );
}

#[test]
fn moving_into_the_inbox_clears_organization_only_after_landing() {
    let mut f = setup();
    let fifty = id(&f, &f.work.clone(), 50);
    f.db.execute(
        "INSERT INTO message_archives (account_id, mailbox_source_id, archive_key, archived_at)
         VALUES (?1, ?2, 'i:'||?3, '2026-10-30T00:00:00.000Z')",
        params![f.inbox.account_id, f.inbox.mailbox_source_id, fifty],
    )
    .unwrap();
    let target = f.inbox.folder_id.clone();
    let archived = |f: &Fixture| {
        f.db.query_row("SELECT EXISTS(SELECT 1 FROM message_archives)", [], |r| {
            r.get::<_, bool>(0)
        })
        .unwrap()
    };
    let batch = schedule(&mut f, std::slice::from_ref(&fifty), &target);
    assert_eq!(
        listed(&f, &f.inbox),
        ["Subject 1", "Subject 2", "Subject 3", "Subject 50"]
    );
    assert!(archived(&f));
    assert!(!f.service.get_email(&fifty).unwrap().summary.archived);
    f.service.cancel_move(&batch.batch_id).unwrap();
    assert!(archived(&f));
    schedule(&mut f, std::slice::from_ref(&fifty), &target);
    let row = claim(&mut f).pop().unwrap();
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Return)
            .unwrap(),
        Outcome::Returned
    );
    assert!(archived(&f));
    schedule(&mut f, std::slice::from_ref(&fifty), &target);
    let row = confirmed_row(&mut f, 51);
    assert!(matches!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Confirmed(_)
    ));
    assert!(!archived(&f));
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
    let mut rows = claim(&mut f);
    rows[0].target_uid_validity = Some(20);
    rows[0].target_uid_next = Some(51);
    assert!(
        f.service
            .storage_mut()
            .prepare_move_command(&mut rows, super::journal::Command::Move)
            .unwrap()
    );
    rows[0].target_uid_next = Some(60);
    assert!(
        !f.service
            .storage_mut()
            .prepare_move_command(&mut rows, super::journal::Command::Move)
            .unwrap()
    );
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
    assert_eq!(
        arrivals.len(),
        1,
        "identical headers do not establish a move"
    );
    f.db.execute("UPDATE message_moves SET step='moved',method='move',attempt_id='receipt',receipt_uid=4,target_uid_validity=?1 WHERE message_id=?2",params![inbox.uid_validity,fifty]).unwrap();
    let arrivals = f
        .service
        .new_arrivals(&inbox, &[4], "2000-01-01T00:00:00.000Z")
        .unwrap();
    assert!(arrivals.is_empty());
}

/// A POP3 account with its three folders (server Inbox, local Sent and local
/// Trash) and two messages in the server Inbox.
struct Pop3Fixture {
    service: AccountService,
    db: Connection,
    account_id: String,
    inbox: String,
    sent: String,
    trash: String,
    first: String,
    second: String,
    _directory: TempDir,
}

fn pop3_setup() -> Pop3Fixture {
    pop3_fixture(None)
}

fn pop3_fixture(raw: Option<&[u8]>) -> Pop3Fixture {
    let directory = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(directory.path(), secrets).unwrap();
    let account = service
        .create(
            serde_json::from_value(json!({
                "requestId": Uuid::new_v4().to_string(),
                "config": {
                    "displayName": "POP3",
                    "emailAddress": "alice@example.com",
                    "providerId": null,
                    "backend": "pop3",
                    "pop3": {"host": "127.0.0.1", "port": 110, "tls": "none",
                             "username": "alice", "leaveOnServer": "keepForever"},
                    "authentication": {"kind": "password", "mode": "pop3",
                                       "password": {"action": "replace", "value": "mail-secret"}},
                    "route": {"kind": "direct"},
                },
            }))
            .unwrap(),
        )
        .unwrap();
    let folders = service.mail_folders(&account.id).unwrap();
    let folder = |role: FolderRole| {
        folders
            .iter()
            .find(|folder| folder.role == role)
            .unwrap()
            .id
            .clone()
    };
    let inbox = folder(FolderRole::Inbox);
    let sent = folder(FolderRole::Sent);
    let trash = folder(FolderRole::Trash);
    let first = Uuid::new_v4().to_string();
    let second = Uuid::new_v4().to_string();
    // Stored the way a POP3 round stores mail: the row and its ledger entry in
    // one transaction.
    let store =
        |uidl: &str, message_id_header: &str, size: u64| crate::storage::pop3::Pop3MessageStore {
            ledger_id: None,
            uidl: uidl.to_owned(),
            uidl_kind: "uidl",
            size: Some(size),
            message_id_header: Some(message_id_header.to_owned()),
            state: crate::storage::pop3::Pop3LedgerState::Fetched,
        };
    let now = "2026-10-31T00:00:00.000Z";
    service
        .pop3_store_message(
            &account.id,
            &account.mailbox_source_id,
            &inbox,
            store("uidl-1", "message-1@example.test", 400),
            crate::storage::sequenced::SequencedMessage {
                message_id: first.clone(),
                header: record(1, false),
                body: raw.map(|bytes| crate::storage::sequenced::SequencedBody {
                    blob: service.body_blobs().put(bytes).unwrap(),
                    rendered: crate::mail::render::render_stored(bytes, &first, false).unwrap(),
                }),
                body_failure: None,
            },
            now,
        )
        .unwrap();
    service
        .pop3_store_message(
            &account.id,
            &account.mailbox_source_id,
            &inbox,
            store("uidl-2", "message-2@example.test", 400),
            crate::storage::sequenced::SequencedMessage {
                message_id: second.clone(),
                header: record(2, true),
                body: None,
                body_failure: None,
            },
            now,
        )
        .unwrap();
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    Pop3Fixture {
        service,
        db,
        account_id: account.id,
        inbox,
        sent,
        trash,
        first,
        second,
        _directory: directory,
    }
}

fn row_of(f: &Pop3Fixture, id: &str) -> (String, u32, u32, String, String) {
    f.db.query_row(
        "SELECT folder_id, uid_validity, uid, sync_link_state, body_retention
         FROM messages WHERE id = ?1",
        [id],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        },
    )
    .unwrap()
}

fn counts(f: &Pop3Fixture, folder_id: &str) -> (u32, u32) {
    f.db.query_row(
        "SELECT total_count, unread_count FROM folders WHERE id = ?1",
        [folder_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

#[test]
fn pop3_mail_moves_into_the_local_trash_at_once_and_keeps_its_row() {
    let mut f = pop3_setup();
    let before_search: i64 =
        f.db.query_row(
            "SELECT rowid FROM search_docs WHERE email_id = ?1",
            [&f.first],
            |row| row.get(0),
        )
        .unwrap();
    let before_conversation: Option<String> =
        f.db.query_row(
            "SELECT conversation_id FROM messages WHERE id = ?1",
            [&f.first],
            |row| row.get(0),
        )
        .unwrap();
    // A stored body row is carried along with the message, never rebuilt.
    f.db.execute(
        "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, plain_text,
            sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
         VALUES (?1, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 10,
            'hello', '<p>hello</p>', 1, '[]', 0, 0, '2026-10-31T00:00:00.000Z')",
        [&f.first],
    )
    .unwrap();

    let scheduled = f
        .service
        .schedule_move(
            std::slice::from_ref(&f.first),
            &f.trash,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    assert!(scheduled.immediate, "a local move is done at once");
    assert_eq!(scheduled.due_at, now());
    assert!(scheduled.skipped_ids.is_empty());

    let (folder, validity, uid, link, retention) = row_of(&f, &f.first);
    assert_eq!(folder, f.trash);
    assert_eq!(validity, crate::mail::PROXY_GENERATION.get());
    assert_eq!(uid, 1, "the target folder mints its own UIDs");
    assert_eq!(link, "detached", "the row no longer names a server copy");
    assert_eq!(retention, "authoritative");

    let after_search: i64 =
        f.db.query_row(
            "SELECT rowid FROM search_docs WHERE email_id = ?1",
            [&f.first],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(after_search, before_search, "the search row is not rebuilt");
    let after_conversation: Option<String> =
        f.db.query_row(
            "SELECT conversation_id FROM messages WHERE id = ?1",
            [&f.first],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(after_conversation, before_conversation);
    let bodies: i64 =
        f.db.query_row(
            "SELECT COUNT(*) FROM message_bodies WHERE message_id = ?1",
            [&f.first],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(bodies, 1);

    // No server work is queued and nothing can be taken back.
    let queued: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_moves", [], |row| row.get(0))
            .unwrap();
    assert_eq!(queued, 0);
    let account = f.account_id.clone();
    let (due, abandoned, _) = f
        .service
        .claim_due_moves(&account, now() + Duration::seconds(6))
        .unwrap();
    assert!(due.is_empty() && abandoned == 0);
    assert_eq!(
        f.service.cancel_move(&scheduled.batch_id).unwrap_err().code,
        ErrorCode::NotFound
    );

    // Both folders count the rows they now hold.
    assert_eq!(counts(&f, &f.inbox), (1, 0));
    assert_eq!(counts(&f, &f.trash), (1, 1));

    // A second move mints the next UID in the same folder.
    f.service
        .schedule_move(
            std::slice::from_ref(&f.second),
            &f.sent,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    assert_eq!(row_of(&f, &f.second).2, 1);
    f.service
        .schedule_move(
            std::slice::from_ref(&f.first),
            &f.sent,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    let (folder, validity, uid, _, _) = row_of(&f, &f.first);
    assert_eq!((folder.as_str(), validity, uid), (f.sent.as_str(), 1, 2));
}

fn ledger_of(f: &Pop3Fixture, message_id: &str) -> (String, Option<String>) {
    f.db.query_row(
        "SELECT state, deleted_locally_at FROM pop3_uidl_state WHERE message_id = ?1",
        [message_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

#[test]
fn a_restore_brings_pop3_mail_back_into_the_inbox_and_clears_the_local_delete_mark() {
    let mut f = pop3_setup();
    let first = f.first.clone();
    // The row and its stored body travel together; neither is rebuilt.
    f.db.execute(
        "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, plain_text,
            sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
         VALUES (?1, 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', 10,
            'hello', '<p>hello</p>', 1, '[]', 0, 0, '2026-10-31T00:00:00.000Z')",
        [&first],
    )
    .unwrap();
    let before_search: i64 =
        f.db.query_row(
            "SELECT rowid FROM search_docs WHERE email_id = ?1",
            [&first],
            |row| row.get(0),
        )
        .unwrap();
    let before_conversation: Option<String> =
        f.db.query_row(
            "SELECT conversation_id FROM messages WHERE id = ?1",
            [&first],
            |row| row.get(0),
        )
        .unwrap();

    f.service
        .schedule_move(
            std::slice::from_ref(&first),
            &f.trash,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    let restored = f
        .service
        .schedule_move(
            std::slice::from_ref(&first),
            &f.inbox,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    assert!(restored.immediate, "a POP3 restore is done at once");
    assert_eq!(restored.due_at, now());
    assert_eq!(
        restored.server_copies_gone, 0,
        "the server still lists the message"
    );

    // The same row, back in the server Inbox under a fresh Inbox UID.
    let (folder, validity, uid, link, retention) = row_of(&f, &first);
    assert_eq!(folder, f.inbox);
    assert_eq!(validity, crate::mail::PROXY_GENERATION.get());
    assert_eq!(
        uid, 3,
        "the Inbox allocator continues after the fetched rows"
    );
    assert_eq!(link, "linked", "the row names the server copy again");
    assert_eq!(retention, "authoritative");
    let (state, deleted_locally_at) = ledger_of(&f, &first);
    assert_eq!(state, "fetched");
    assert!(deleted_locally_at.is_none());

    let after_search: i64 =
        f.db.query_row(
            "SELECT rowid FROM search_docs WHERE email_id = ?1",
            [&first],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(after_search, before_search, "the search row is not rebuilt");
    let after_conversation: Option<String> =
        f.db.query_row(
            "SELECT conversation_id FROM messages WHERE id = ?1",
            [&first],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(after_conversation, before_conversation);
    let bodies: i64 =
        f.db.query_row(
            "SELECT COUNT(*) FROM message_bodies WHERE message_id = ?1",
            [&first],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(bodies, 1);

    // Both folders count the rows they now hold; nothing waits on a server.
    assert_eq!(counts(&f, &f.inbox), (2, 1));
    assert_eq!(counts(&f, &f.trash), (0, 0));
    let queued: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_moves", [], |row| row.get(0))
            .unwrap();
    assert_eq!(queued, 0);
}

#[test]
fn restoring_withdraws_a_deletion_that_was_only_waiting_for_the_server() {
    let mut f = pop3_setup();
    let first = f.first.clone();
    f.service
        .schedule_move(
            std::slice::from_ref(&first),
            &f.trash,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    // The account's policy had advanced the UIDL for a `DELE` next round.
    f.db.execute(
        "UPDATE pop3_uidl_state SET state = 'delete_pending' WHERE message_id = ?1",
        [&first],
    )
    .unwrap();

    let restored = f
        .service
        .schedule_move(
            std::slice::from_ref(&first),
            &f.inbox,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    assert_eq!(restored.server_copies_gone, 0);
    let (state, deleted_locally_at) = ledger_of(&f, &first);
    assert_eq!(
        state, "fetched",
        "the server copy is kept, as it was fetched"
    );
    assert!(deleted_locally_at.is_none());
    assert_eq!(row_of(&f, &first).3, "linked");
}

#[test]
fn restoring_mail_the_server_no_longer_holds_keeps_it_on_this_device() {
    for state in ["deleted", "gone"] {
        let mut f = pop3_setup();
        let first = f.first.clone();
        f.service
            .schedule_move(
                std::slice::from_ref(&first),
                &f.trash,
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap();
        f.db.execute(
            "UPDATE pop3_uidl_state SET state = ?2 WHERE message_id = ?1",
            rusqlite::params![&first, state],
        )
        .unwrap();

        let restored = f
            .service
            .schedule_move(
                std::slice::from_ref(&first),
                &f.inbox,
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap();
        assert_eq!(restored.server_copies_gone, 1, "{state}");
        // It is in the inbox on this device, but detached from a copy that
        // no longer exists.
        let (folder, _, uid, link, _) = row_of(&f, &first);
        assert_eq!(
            (folder.as_str(), uid, link.as_str()),
            (f.inbox.as_str(), 3, "detached")
        );
        assert_eq!(
            ledger_of(&f, &first).0,
            state,
            "the tombstone stays a tombstone"
        );
        assert_eq!(counts(&f, &f.inbox).1, 1);
    }

    // A row with no ledger entry at all is the same case: the server copy's
    // identity is gone, so the message is local-only mail in the inbox.
    let mut f = pop3_setup();
    let first = f.first.clone();
    f.service
        .schedule_move(
            std::slice::from_ref(&first),
            &f.trash,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    f.db.execute(
        "DELETE FROM pop3_uidl_state WHERE message_id = ?1",
        [&first],
    )
    .unwrap();
    let restored = f
        .service
        .schedule_move(
            std::slice::from_ref(&first),
            &f.inbox,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    assert_eq!(restored.server_copies_gone, 1);
    assert_eq!(row_of(&f, &first).3, "detached");
}

#[test]
fn a_pop3_restore_only_takes_mail_back_into_its_own_inbox() {
    let mut f = pop3_setup();
    let first = f.first.clone();
    f.service
        .schedule_move(
            std::slice::from_ref(&first),
            &f.trash,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    // Another account's local folder is not a restore: crossing accounts is
    // copying plus deleting, which a move never does.
    let local = f.service.create_local_folder("Saved", None).unwrap();
    assert_eq!(
        f.service
            .schedule_move(
                std::slice::from_ref(&first),
                &local.id,
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );

    // POP3 has one server folder, the Inbox: a second remote folder cannot be
    // a restore target.
    let source: String =
        f.db.query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [&f.account_id],
            |row| row.get(0),
        )
        .unwrap();
    f.db.execute(
        "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id,
            name, delimiter, role, selectable, attributes, unread_count, total_count,
            uid_next, uid_validity, synced_at, origin)
         VALUES ('archive', ?1, ?2, 'Archive', NULL, 'Archive', NULL, 'other', 1, '[]', 0, 0,
            NULL, 1, '', 'remote')",
        rusqlite::params![&f.account_id, &source],
    )
    .unwrap();
    assert_eq!(
        f.service
            .schedule_move(
                std::slice::from_ref(&first),
                "archive",
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
    // Neither refusal moved anything.
    let (folder, ..) = row_of(&f, &first);
    assert_eq!(folder, f.trash);
}

#[test]
fn a_restore_needs_the_message_to_be_visible_and_out_of_the_target() {
    let mut f = pop3_setup();
    let first = f.first.clone();
    // Mail still in the inbox cannot be "restored" to where it already is.
    assert_eq!(
        f.service
            .schedule_move(
                std::slice::from_ref(&first),
                &f.inbox,
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
    // Unknown ids are missing, never invented.
    assert_eq!(
        f.service
            .schedule_move(
                &[Uuid::new_v4().to_string()],
                &f.inbox,
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

#[test]
fn local_container_mail_moves_between_its_folders_in_place() {
    let directory = TempDir::new().unwrap();
    let mut storage = crate::storage::Storage::open(directory.path()).unwrap();
    let from = storage.create_local_folder("Inbox-ish", None).unwrap();
    let to = storage.create_local_folder("Saved", None).unwrap();
    let message_id = Uuid::new_v4().to_string();
    storage
        .store_sequenced_message_batch(
            &from.account_id,
            "local",
            &from.id,
            crate::storage::sequenced::BatchDefaults {
                sync_link_state: crate::mail::SyncLinkState::LocalOnly,
                body_retention: crate::mail::BodyRetention::Authoritative,
            },
            &[crate::storage::sequenced::SequencedMessage {
                message_id: message_id.clone(),
                header: record(1, false),
                body: None,
                body_failure: None,
            }],
        )
        .unwrap();
    let scheduled = storage
        .schedule_move(
            std::slice::from_ref(&message_id),
            &to.id,
            super::MoveMode::All,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    assert!(scheduled.immediate);

    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    let row: (String, u32, u32, String) = db
        .query_row(
            "SELECT folder_id, uid_validity, uid, sync_link_state FROM messages WHERE id = ?1",
            [&message_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(row, (to.id.clone(), 1, 1, "local_only".to_owned()));
    let count = |id: &str| -> (u32, u32) {
        db.query_row(
            "SELECT total_count, unread_count FROM folders WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(count(&from.id), (0, 0));
    assert_eq!(count(&to.id), (1, 1));
}

#[test]
fn a_local_target_needs_an_account_that_owns_local_folders() {
    let mut f = setup();
    let first = id(&f, &f.inbox.clone(), 1);
    // A local folder inside an IMAP account is not something a move may use:
    // IMAP files mail on the server only.
    f.db.execute(
        "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name,
            delimiter, role, selectable, attributes, unread_count, total_count, uid_next,
            uid_validity, synced_at, origin)
         VALUES ('local-here', ?1, ?2, 'local:here', NULL, 'Local', NULL, 'other', 1, '[]',
            0, 0, NULL, 1, '2026-10-31T00:00:00.000Z', 'local')",
        params![f.inbox.account_id, f.inbox.mailbox_source_id],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO folder_seq (folder_id, generation, highest_uid) VALUES ('local-here', 1, 0)",
        [],
    )
    .unwrap();
    assert_eq!(
        f.service
            .schedule_move(
                std::slice::from_ref(&first),
                "local-here",
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );

    // Another account's folder is copying plus deleting, which a move is not.
    let elsewhere = f.service.create_local_folder("Elsewhere", None).unwrap();
    assert_eq!(
        f.service
            .schedule_move(
                std::slice::from_ref(&first),
                &elsewhere.id,
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
    // The target the message already sits in is refused as before.
    assert_eq!(
        f.service
            .schedule_move(
                std::slice::from_ref(&first),
                &f.inbox.folder_id,
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
    assert_eq!(listed(&f, &f.inbox).len(), 3);
}

#[test]
fn a_draft_or_a_queued_deletion_keeps_a_message_out_of_a_local_folder() {
    let mut f = pop3_setup();
    // The POP3 container has no Drafts folder, so give the account one.
    f.db.execute(
        "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name,
            delimiter, role, selectable, attributes, unread_count, total_count, uid_next,
            uid_validity, synced_at, origin)
         SELECT 'pop3-drafts', id, mailbox_source_id, 'local:drafts', NULL, 'Drafts',
            NULL, 'drafts', 1, '[]', 0, 0, NULL, 1, '2026-10-31T00:00:00.000Z', 'local'
         FROM accounts WHERE id = ?1",
        [&f.account_id],
    )
    .unwrap();
    assert_eq!(
        f.service
            .schedule_move(
                std::slice::from_ref(&f.first),
                "pop3-drafts",
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );

    // A message already waiting to be deleted cannot also be moved.
    f.service
        .schedule_deletion(
            std::slice::from_ref(&f.second),
            true,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    assert_eq!(
        f.service
            .schedule_move(
                std::slice::from_ref(&f.second),
                &f.sent,
                super::MoveMode::All,
                now(),
                Duration::seconds(5),
            )
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    // And it is still where it was.
    assert_eq!(row_of(&f, &f.second).0, f.inbox);
}

#[test]
fn due_boundary_is_exact_for_batches_and_immediate_for_rules() {
    let mut f = setup();
    let ids = [id(&f, &f.inbox, 1), id(&f, &f.inbox, 2)];
    let target = f.work.folder_id.clone();
    let account = f.inbox.account_id.clone();
    let batch = schedule(&mut f, &ids, &target);
    let edge = now() + Duration::milliseconds(4999);
    assert!(
        f.service
            .claim_due_moves(&account, edge)
            .unwrap()
            .0
            .is_empty()
    );
    f.service.cancel_move(&batch.batch_id).unwrap();
    assert_eq!(listed(&f, &f.inbox).len(), 3);
    let batch = schedule(&mut f, &ids, &target);
    assert_eq!(
        f.service
            .claim_due_moves(&account, now() + Duration::seconds(5))
            .unwrap()
            .0
            .len(),
        2
    );
    assert_eq!(
        f.service.cancel_move(&batch.batch_id).unwrap_err().code,
        ErrorCode::AlreadyMoving
    );
    for row in claim(&mut f) {
        assert_eq!(
            f.service
                .storage_mut()
                .settle_move(&row, Decision::Return)
                .unwrap(),
            Outcome::Returned
        );
    }
    let rule = f
        .service
        .schedule_move(
            &ids,
            &target,
            super::MoveMode::Partial,
            now(),
            Duration::zero(),
        )
        .unwrap();
    assert_eq!(rule.due_at, now());
    assert_eq!(
        f.service.claim_due_moves(&account, now()).unwrap().0.len(),
        2
    );
}

#[test]
fn move_batch_counts_only_scheduled_rows_and_rolls_back_failed_undo() {
    let mut f = setup();
    let first = id(&f, &f.inbox, 1);
    let third = id(&f, &f.inbox, 3);
    let rows = [first.clone(), third, first, "missing".into()];
    let batch = f
        .service
        .schedule_move(
            &rows,
            &f.work.folder_id,
            super::MoveMode::Partial,
            now(),
            Duration::seconds(5),
        )
        .unwrap();
    assert_eq!(batch.skipped_ids, ["missing"]);
    let snapshot = || {
        f.db.query_row(
            "SELECT total, executing, cancelled, unconfirmed, result_version
             FROM message_move_batches WHERE batch_id=?1",
            [&batch.batch_id],
            |r| {
                Ok((
                    r.get::<_, u32>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, u32>(2)?,
                    r.get::<_, u32>(3)?,
                    r.get::<_, u32>(4)?,
                ))
            },
        )
        .unwrap()
    };
    let initial = snapshot();
    assert_eq!(initial, (2, 2, 0, 0, 1));
    f.db.execute_batch(
        "CREATE TRIGGER fail_cancel BEFORE UPDATE OF cancelled ON message_move_batches
        WHEN NEW.cancelled > 0 BEGIN SELECT RAISE(ABORT, 'forced undo failure'); END;",
    )
    .unwrap();
    assert!(f.service.cancel_move(&batch.batch_id).is_err());
    assert_eq!(snapshot(), initial);
    assert_eq!((unread(&f, &f.inbox), unread(&f, &f.work)), (0, 2));
    f.db.execute_batch("DROP TRIGGER fail_cancel").unwrap();
    f.service.cancel_move(&batch.batch_id).unwrap();
    assert_eq!(snapshot(), (2, 0, 2, 0, 3));
    assert!(f.service.cancel_move(&batch.batch_id).is_err());
    assert_eq!(snapshot(), (2, 0, 2, 0, 3));
}

fn enter_recovery(f: &mut Fixture, email: &str) {
    let target = f.work.folder_id.clone();
    schedule(f, &[email.to_owned()], &target);
    let row = claim(f).pop().unwrap();
    let tx = f.db.transaction().unwrap();
    assert!(super::journal::handoff(&tx, &row, "unknown", true, false).unwrap());
    tx.commit().unwrap();
}

#[test]
fn recovery_only_mail_is_unavailable_to_ordinary_callers_and_sync_replay() {
    let mut f = setup();
    let email = id(&f, &f.inbox, 1);
    let ids = std::slice::from_ref(&email);
    let old = f.service.body_identity(&email).unwrap();
    f.service
        .set_message_flag(&email, crate::storage::Flag::Flagged, true)
        .unwrap();
    enter_recovery(&mut f, &email);
    assert_eq!(listed(&f, &f.inbox), ["Subject 2", "Subject 3"]);
    assert_eq!(listed(&f, &f.work), ["Subject 50"]);
    assert_eq!(
        f.service.get_email(&email).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(f.service.body_identity(&email).is_err());
    assert!(!f.service.body_current(&old).unwrap());
    assert!(
        f.service
            .pending_flag_changes(&f.inbox.account_id, 20)
            .unwrap()
            .is_empty()
    );
    assert!(
        f.service
            .set_message_flag(&email, crate::storage::Flag::Seen, true)
            .is_err()
    );
    assert!(f.service.archive_messages(ids).is_err());
    assert!(
        f.service
            .schedule_move(
                ids,
                &f.work.folder_id,
                super::MoveMode::All,
                now(),
                Duration::zero()
            )
            .is_err()
    );
    assert!(
        f.service
            .schedule_deletion(ids, true, now(), Duration::zero())
            .is_err()
    );
    let mut replay = record(1, true);
    replay.subject = "Changed".into();
    assert_eq!(
        f.service
            .store_message_batch(&f.inbox, &[replay], 3)
            .unwrap(),
        Some(0)
    );
    assert_eq!(
        f.service
            .store_message_batch(&f.inbox, &[record(1, true)], 3)
            .unwrap(),
        Some(0)
    );
    assert_eq!(f.service.mark_deleted(&f.inbox, &[1]).unwrap(), Some(0));
    assert_eq!(
        f.service
            .apply_flags(&f.inbox, &[(1, vec!["\\Seen".into()])])
            .unwrap(),
        Some(0)
    );
    f.service.storage_mut().finish_deletions(ids).unwrap();
    let valid: bool = f.db.query_row(
        "SELECT remote_state='present' AND id IN (SELECT message_id FROM message_move_resolutions) AND sync_link_state='detached'
        AND subject='Subject 1' AND is_read=0 AND is_flagged=1
        AND NOT EXISTS(SELECT 1 FROM message_moves)
        AND EXISTS(SELECT 1 FROM flag_changes WHERE message_id=?1 AND wanted=1)
        AND EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=?1 AND evidence_version=2)
        AND NOT EXISTS(SELECT 1 FROM search_docs WHERE email_id=?1)
        AND EXISTS(SELECT 1 FROM message_move_batches WHERE executing=0 AND pending=1 AND result_version=2)
        FROM messages WHERE id=?1",
        [&email], |r| r.get(0),
    ).unwrap();
    assert!(valid);
}

#[test]
fn recovery_only_mail_keeps_pins_and_releases_only_ordinary_cache() {
    let mut f = setup();
    let first = id(&f, &f.inbox, 1);
    let third = id(&f, &f.inbox, 3);
    let raw = b"From: a@example.test\r\nSubject: hello\r\n\r\nprivate message";
    let blob = f.service.body_blobs().put(raw).unwrap();
    for email in [&first, &third] {
        let identity = f.service.body_identity(email).unwrap();
        let rendered = crate::mail::render::render_stored(raw, email, false).unwrap();
        assert!(f.service.body_begin(&identity).unwrap());
        assert!(f.service.body_commit(&identity, &blob, &rendered).unwrap());
    }
    assert!(f.service.offline_mark_pinned(&first).unwrap());
    for email in [&first, &third] {
        enter_recovery(&mut f, email);
    }
    assert!(!f.service.offline_mark_pinned(&third).unwrap());
    assert!(f.service.export_message_blob(&first).is_err());
    let local = f.service.create_local_folder("Contracts", None).unwrap();
    assert!(
        f.service
            .copy_messages_to_local(std::slice::from_ref(&first), &local.id)
            .is_err()
    );
    assert_eq!(f.service.offline_clear_all().unwrap(), 1);
    let kept: bool =
        f.db.query_row(
            "SELECT body_retention='pinned' AND body_state='ready'
        AND EXISTS(SELECT 1 FROM message_bodies WHERE message_id=?1)
        AND NOT EXISTS(SELECT 1 FROM message_bodies WHERE message_id=?2)
        FROM messages WHERE id=?1",
            params![first, third],
            |r| r.get(0),
        )
        .unwrap();
    assert!(kept);
}

fn journal_rows(f: &mut Fixture) -> Vec<super::PendingMove> {
    let ids = [id(f, &f.inbox, 1), id(f, &f.inbox, 3)];
    let target = f.work.folder_id.clone();
    schedule(f, &ids, &target);
    let mut rows = claim(f);
    for m in &mut rows {
        m.target_uid_validity = Some(20);
        m.target_uid_next = Some(51);
    }
    rows
}

#[test]
fn journal_persists_exact_range_and_rejects_old_receipts() {
    use super::journal::{Command, Receipt, Step, handoff};
    let mut f = setup();
    let mut rows = journal_rows(&mut f);
    let mut stale = rows.clone();
    stale[1].progress.revision += 1;
    assert!(
        !f.service
            .storage_mut()
            .prepare_move_command(&mut stale, Command::Copy)
            .unwrap()
    );
    assert!(
        claim(&mut f)
            .iter()
            .all(|m| m.progress.step == Step::Unsent && m.progress.attempt.is_none())
    );
    assert!(
        f.service
            .storage_mut()
            .prepare_move_command(&mut rows, Command::Copy)
            .unwrap()
    );
    assert_eq!(rows[0].progress.attempt, rows[1].progress.attempt);
    assert!(rows[0].progress.attempt.is_some());
    let mut after_disconnect = claim(&mut f);
    assert_eq!(after_disconnect, rows);
    assert!(
        !f.service
            .storage_mut()
            .prepare_move_command(&mut after_disconnect, Command::Copy)
            .unwrap()
    );
    assert!(
        !f.service
            .storage_mut()
            .prepare_move_command(&mut after_disconnect, Command::MarkDeleted)
            .unwrap()
    );
    let receipts = [Receipt::Target(51), Receipt::Unknown];
    assert_eq!(
        f.service
            .storage_mut()
            .save_move_receipts(&mut rows, &receipts)
            .unwrap(),
        [true, true]
    );
    assert_eq!(
        f.service
            .storage_mut()
            .save_move_receipts(&mut after_disconnect, &receipts)
            .unwrap(),
        [false, false]
    );
    assert_eq!(claim(&mut f), rows);
    assert!(
        !f.service
            .storage_mut()
            .prepare_move_command(&mut rows, Command::MarkDeleted)
            .unwrap()
    );
    assert!(
        f.service
            .storage_mut()
            .prepare_move_command(&mut rows[..1], Command::MarkDeleted)
            .unwrap()
    );
    assert_ne!(rows[0].progress.attempt, rows[1].progress.attempt);
    assert_eq!(
        f.service
            .storage_mut()
            .save_move_receipts(&mut rows[..1], &[Receipt::Marked])
            .unwrap(),
        [true]
    );
    assert!(
        f.service
            .storage_mut()
            .prepare_move_command(&mut rows[..1], Command::Expunge)
            .unwrap()
    );
    assert_eq!(
        f.service
            .storage_mut()
            .save_move_receipts(&mut rows[..1], &[Receipt::Expunged])
            .unwrap(),
        [true]
    );
    assert_eq!(rows[0].progress.receipt_uid, Some(51));
    let tx = f.db.transaction().unwrap();
    assert!(!handoff(&tx, &after_disconnect[0], "unknown", true, false).unwrap());
    assert!(handoff(&tx, &rows[1], "unknown", true, false).unwrap());
    assert!(!handoff(&tx, &rows[1], "unknown", true, false).unwrap());
    tx.commit().unwrap();
    assert_eq!((unread(&f, &f.inbox), unread(&f, &f.work)), (0, 1));
    assert_eq!(claim(&mut f), rows[..1]);
    let snapshot: String = f.db.query_row(
        "SELECT json_array(total,executing,pending,confirmed,result_version) FROM message_move_batches",
        [], |r| r.get(0),
    ).unwrap();
    assert_eq!(snapshot, "[2,1,1,0,2]");
}

#[test]
fn journal_rollback_at_begin_write_and_commit_never_allows_next_step() {
    use super::journal::{Command, Receipt};
    for before_receipt in [false, true] {
        for fault in ["begin", "write", "commit"] {
            let mut f = setup();
            let mut rows = journal_rows(&mut f);
            let storage = f.service.storage_mut();
            if before_receipt {
                assert!(
                    storage
                        .prepare_move_command(&mut rows, Command::Copy)
                        .unwrap()
                );
            }
            let before = rows.clone();
            storage.db.execute_batch(match fault {
                "begin"=>"PRAGMA query_only=ON;",
                "write"=>"CREATE TEMP TRIGGER fault BEFORE UPDATE ON message_moves BEGIN SELECT RAISE(ABORT,'write failure'); END;",
                _=>"CREATE TABLE fault(id TEXT REFERENCES accounts(id) DEFERRABLE INITIALLY DEFERRED);
                    CREATE TEMP TRIGGER fault AFTER UPDATE ON message_moves BEGIN INSERT INTO fault VALUES('missing'); END;",
            }).unwrap();
            if before_receipt {
                assert!(
                    storage
                        .save_move_receipts(&mut rows, &[Receipt::Target(51), Receipt::Target(52)])
                        .is_err()
                );
            } else {
                assert!(
                    storage
                        .prepare_move_command(&mut rows, Command::Copy)
                        .is_err()
                );
            }
            assert!(storage.db.is_autocommit());
            assert_eq!(
                storage
                    .db
                    .query_row("PRAGMA synchronous", [], |r| r.get::<_, u32>(0))
                    .unwrap(),
                1
            );
            storage
                .db
                .execute_batch("PRAGMA query_only=OFF; DROP TRIGGER IF EXISTS temp.fault;")
                .unwrap();
            assert_eq!(rows, before);
            assert!(
                !storage
                    .prepare_move_command(&mut rows, Command::MarkDeleted)
                    .unwrap()
            );
            let actual = claim(&mut f);
            assert_eq!(actual[0].progress, before[0].progress);
            assert_eq!(actual[1].progress, before[1].progress);
            assert_eq!(actual[0].target_uid_validity, before_receipt.then_some(20));
        }
    }
}

#[test]
fn journal_saves_each_remote_id_before_local_mapping() {
    use super::journal::{Command, Receipt};
    for command in [Command::Move, Command::Graph, Command::Ews] {
        let mut f = setup();
        let mut rows = journal_rows(&mut f);
        let first = &mut rows[..1];
        assert!(
            f.service
                .storage_mut()
                .prepare_move_command(first, command)
                .unwrap()
        );
        let receipt = if command == Command::Move {
            Receipt::Target(53)
        } else {
            Receipt::Remote {
                id: "new-id".into(),
                change_key: Some("v1".into()),
            }
        };
        assert_eq!(
            f.service
                .storage_mut()
                .save_move_receipts(first, &[receipt])
                .unwrap(),
            [true]
        );
        let mut reloaded = claim(&mut f);
        assert_eq!(reloaded[0], first[0]);
        assert!(
            !f.service
                .storage_mut()
                .prepare_move_command(&mut reloaded[..1], command)
                .unwrap()
        );
        assert!(reloaded[1].progress.attempt.is_none());
    }
}

#[test]
fn journal_rejects_colliding_receipts_and_rolls_back_incomplete_handoff() {
    use super::journal::{Command, Receipt, handoff};
    let mut f = setup();
    let mut rows = journal_rows(&mut f);
    let storage = f.service.storage_mut();
    assert!(
        storage
            .prepare_move_command(&mut rows, Command::Copy)
            .unwrap()
    );
    assert_eq!(
        storage
            .save_move_receipts(&mut rows, &[Receipt::Target(51), Receipt::Target(51)])
            .unwrap(),
        [false, false]
    );
    assert_eq!(
        storage
            .save_move_receipts(&mut rows, &[Receipt::Target(40), Receipt::Target(52)])
            .unwrap(),
        [false, true]
    );
    assert!(
        !storage
            .prepare_move_command(&mut rows[..1], Command::MarkDeleted)
            .unwrap()
    );
    for failure in ["message_move_batches", "folders"] {
        let tx = f.db.transaction().unwrap();
        tx.execute_batch(&format!("CREATE TEMP TRIGGER fault BEFORE UPDATE ON {failure} BEGIN SELECT RAISE(ABORT,'handoff'); END;")).unwrap();
        assert!(handoff(&tx, &rows[0], "unknown", false, true).is_err());
        tx.rollback().unwrap();
        assert_eq!(claim(&mut f), rows);
        assert_eq!((unread(&f, &f.inbox), unread(&f, &f.work)), (0, 2));
        let intact:bool=f.db.query_row("SELECT executing=2 AND result_version=1 AND NOT EXISTS(SELECT 1 FROM message_move_resolutions) FROM message_move_batches",[],|r|r.get(0)).unwrap();
        assert!(intact);
    }
    let tx = f.db.transaction().unwrap();
    assert!(handoff(&tx, &rows[0], "unknown", false, true).unwrap());
    tx.commit().unwrap();
    let gone: bool =
        f.db.query_row(
            "SELECT remote_state='deleted' AND id IN (SELECT message_id FROM message_move_resolutions) FROM messages WHERE id=?1",
            [&rows[0].message_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(gone);
}

fn replace(f: &mut Fixture, records: &[FolderRecord]) -> Result<bool, crate::AppError> {
    f.service
        .storage_mut()
        .replace_folders(
            &f.inbox.account_id,
            &f.inbox.mailbox_source_id,
            records,
            "2026-11-01T00:00:00.000Z",
        )
        .map(|result| result.is_some())
}

#[test]
fn vanished_folders_preserve_originals_before_cascade_and_hide_retention_folder() {
    let mut f = setup();
    let first = id(&f, &f.inbox, 1);
    let second = id(&f, &f.inbox, 2);
    let third = id(&f, &f.inbox, 3);
    f.service
        .set_message_flag(&first, crate::storage::Flag::Flagged, true)
        .unwrap();
    f.db.execute("INSERT INTO
            drafts(id,account_id,kind,source_email_id,to_addresses,cc_addresses,bcc_addresses,subject,body_text,created_at,updated_at,client_mutation_id,create_canonical)
            VALUES (?1,?2,'reply',?3,'[]','[]','[]','','','t','t',?1,'')",params![Uuid::new_v4().to_string(),f.inbox.account_id,first]).unwrap();
    f.db.execute(
        "INSERT INTO message_action_states VALUES (?1,'key','added','t')",
        [&first],
    )
    .unwrap();
    enter_recovery(&mut f, &first);
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&second), &target);
    let _ = claim(&mut f);
    f.db.execute(
        "UPDATE message_moves SET step='copied',method='copy',receipt_uid=75,attempt_id='a'
            WHERE message_id=?1",
        [&second],
    )
    .unwrap();
    schedule(&mut f, std::slice::from_ref(&third), &target);
    f.db.execute_batch("CREATE TRIGGER fail_cleanup BEFORE DELETE ON folders BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    assert!(replace(&mut f, &[]).is_err());
    assert_eq!(
        f.db.query_row("SELECT count(*) FROM message_moves", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    f.db.execute_batch("DROP TRIGGER fail_cleanup").unwrap();
    assert!(replace(&mut f, &[]).unwrap());
    let count: i64 =
        f.db.query_row(
            "SELECT count(DISTINCT m.uid) FROM messages m JOIN folders f ON f.id=m.folder_id JOIN
            message_move_resolutions r ON r.message_id=m.id JOIN message_move_batches b ON
            b.batch_id=r.batch_id WHERE f.move_retention=1 AND f.selectable=0 AND
            m.id IN (SELECT message_id FROM message_move_resolutions) AND m.sync_link_state='detached' AND m.remote_state='present' AND
            r.folder_id=?1 AND r.target_folder_id=?2 AND r.state='unresolved' AND b.unresolved=1",
            params![f.inbox.folder_id, target],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 3);
    let hidden: String =
        f.db.query_row("SELECT id FROM folders WHERE move_retention=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(
        f.service
            .storage()
            .mail_folders(&f.inbox.account_id)
            .unwrap()
            .is_empty()
    );
    assert!(f.service.storage().folder_location(&hidden).is_err());
    assert!(f.service.rename_local_folder(&hidden, "Visible").is_err());
    assert!(
        f.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM drafts d JOIN message_action_states s ON
            s.message_id=d.source_email_id JOIN flag_changes c ON c.message_id=s.message_id WHERE
            s.message_id=?1 AND c.operation_version>0) AND EXISTS(SELECT 1 FROM
            message_move_resolutions WHERE message_id=?2 AND receipt_uid=75 AND attempt_id='a')",
            params![first, second],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
    assert!(replace(&mut f, &[folder("Work", FolderRole::Other)]).unwrap());
    assert!(
        f.db.query_row(
            "SELECT id<>?1 FROM folders WHERE remote_name='Work'",
            [&target],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
    assert!(claim(&mut f).is_empty());
}

#[test]
fn vanished_target_returns_only_unsent_mail_and_blocks_cleanup_during_verification() {
    let mut f = setup();
    let first = id(&f, &f.inbox, 1);
    let second = id(&f, &f.inbox, 2);
    let target = f.work.folder_id.clone();
    let batch = schedule(&mut f, std::slice::from_ref(&second), &target);
    assert!(
        crate::storage::local::ensure_no_active_folder_work(&f.db, std::slice::from_ref(&target))
            .is_err()
    );
    f.service.cancel_move(&batch.batch_id).unwrap();
    enter_recovery(&mut f, &first);
    for folder in [&f.inbox.folder_id, &target] {
        let tx = f.db.transaction().unwrap();
        assert!(
            crate::storage::local::ensure_no_active_folder_work(&tx, std::slice::from_ref(folder))
                .is_err()
        );
    }
    let batch = schedule(&mut f, std::slice::from_ref(&second), &target);
    let listing = [folder("INBOX", FolderRole::Inbox)];
    for (returned, unresolved) in [(1, 1), (0, 0)] {
        let changes = f
            .service
            .apply_folder_listing(&f.inbox.account_id, &f.inbox.mailbox_source_id, &listing)
            .unwrap()
            .unwrap();
        assert_eq!(
            (changes.returned, changes.unresolved),
            (returned, unresolved)
        );
    }
    assert_eq!(listed(&f, &f.inbox), ["Subject 2", "Subject 3"]);
    assert!(
        f.db.query_row(
            "SELECT returned=1 AND NOT EXISTS(SELECT 1 FROM folders WHERE move_retention=1) AND
            EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=?2 AND
            state='unresolved') FROM message_move_batches WHERE batch_id=?1",
            params![batch.batch_id, first],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
}

#[test]
fn vanished_source_needs_confirmation_and_never_migrates_evidence() {
    for remove in [true, false] {
        let mut f = setup();
        let first = id(&f, &f.inbox, 1);
        enter_recovery(&mut f, &first);
        f.db.execute(
            "UPDATE messages SET remote_state='deleted' WHERE id=?1",
            [&first],
        )
        .unwrap();
        assert!(replace(&mut f, &[folder("Work", FolderRole::Other)]).unwrap());
        let account = f.inbox.account_id.clone();
        let revision =
            f.db.query_row(
                "SELECT revision FROM accounts WHERE id=?1",
                [&account],
                |r| r.get::<_, u32>(0),
            )
            .unwrap();
        let mut change = |confirmed| -> Result<(), crate::AppError> {
            if remove {
                f.service.remove(crate::RemoveAccountRequest {
                    account_id: account.clone(),
                    expected_revision: revision,
                    confirm_authoritative_destroy: confirmed,
                })?;
            } else {
                let mut conn = config(json!({"kind":"direct"}));
                conn.as_object_mut().unwrap().remove("displayName");
                conn.as_object_mut().unwrap().remove("color");
                conn["imap"]["host"] = json!("new.example.test");
                conn["authentication"]["password"] = json!({"action":"replace","value":"fixture"});
                f.service.update_connection(serde_json::from_value(json!({"accountId":account,"expectedRevision":revision,"connection":conn,"localFolderSourcePolicy":crate::LocalFolderSourcePolicy::MigrateLocalFolders,"confirmAuthoritativeDestroy":confirmed})).unwrap())?;
            }
            Ok(())
        };
        assert_eq!(
            change(false).unwrap_err().code,
            ErrorCode::AuthoritativeDestroyConfirmationRequired
        );
        change(true).unwrap();
        for table in [
            "message_moves",
            "message_move_batches",
            "message_move_resolutions",
            "folders WHERE move_retention=1",
            "pragma_foreign_key_check",
        ] {
            assert_eq!(
                f.db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, u32>(0))
                    .unwrap(),
                0,
                "{table}"
            );
        }
        assert!(!replace(&mut f, &[folder("INBOX", FolderRole::Inbox)]).unwrap());
    }
}

fn recovery_key(f: &Fixture, message: &str) -> super::recovery::RecoveryKey {
    f.db.query_row(
        "SELECT r.batch_id,b.result_version FROM message_move_resolutions r
     JOIN message_move_batches b ON b.batch_id=r.batch_id WHERE r.message_id=?1",
        [message],
        |r| {
            Ok(super::recovery::RecoveryKey {
                account: f.inbox.account_id.clone(),
                batch: r.get(0)?,
                message: message.to_owned(),
                version: r.get(1)?,
            })
        },
    )
    .unwrap()
}

#[test]
fn recovery_reads_only_verified_complete_local_mime_and_retains_the_pin() {
    let mut f = setup();
    let first = id(&f, &f.inbox, 1);
    let raw=b"From: fixture@example.test\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=abc\r\n\r\n--abc\r\nContent-Type: text/plain\r\n\r\ncontract\r\n--abc\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=contract.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjQKAP+ADQo=\r\n--abc--\r\n";
    let blob = f.service.body_blobs().put(raw).unwrap();
    let identity = f.service.body_identity(&first).unwrap();
    let rendered = crate::mail::render::render_stored(raw, &first, false).unwrap();
    assert!(f.service.body_begin(&identity).unwrap());
    assert!(f.service.body_commit(&identity, &blob, &rendered).unwrap());
    assert!(f.service.offline_mark_pinned(&first).unwrap());
    enter_recovery(&mut f, &first);
    let old = recovery_key(&f, &first);
    assert!(replace(&mut f, &[]).unwrap());
    assert_eq!(f.service.offline_clear_all().unwrap(), 0);
    let key = recovery_key(&f, &first);
    let read = |k| f.service.storage().verified_move_original(k);
    assert!(read(&old).is_err());
    let mut foreign = key.clone();
    foreign.account = "different".into();
    assert!(read(&foreign).is_err());
    assert_eq!(read(&key).unwrap(), (blob.clone(), raw.to_vec()));
    assert!(f.db.query_row("SELECT EXISTS(SELECT 1 FROM message_parts WHERE message_id=?1 AND filename='contract.pdf')",[&first],|r|r.get::<_,bool>(0)).unwrap());
    f.db.execute(
        "UPDATE message_bodies SET is_partial=1 WHERE message_id=?1",
        [&first],
    )
    .unwrap();
    assert!(read(&key).is_err());
    f.db.execute(
        "UPDATE message_bodies SET is_partial=0 WHERE message_id=?1",
        [&first],
    )
    .unwrap();
    let path = f
        .service
        .body_blobs()
        .root_path()
        .join(&blob.sha256[..2])
        .join(&blob.sha256);
    std::fs::write(&path, vec![0; raw.len()]).unwrap();
    assert!(read(&key).is_err());
    std::fs::remove_file(path).unwrap();
    assert!(read(&key).is_err());
    assert!(
        f.db.query_row(
            "SELECT body_retention='pinned' FROM messages WHERE id=?1",
            [&first],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
}

#[test]
fn recovery_discards_only_the_requested_flag_version_and_closes_only_when_unused() {
    use crate::storage::Flag;
    let mut f = setup();
    let first = id(&f, &f.inbox, 1);
    for flag in [Flag::Seen, Flag::Flagged] {
        f.service.set_message_flag(&first, flag, true).unwrap();
    }
    let star = |db: &Connection| {
        db.query_row(
            "SELECT operation_version FROM flag_changes WHERE message_id=?1 AND flag='flagged'",
            [&first],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    let old = star(&f.db);
    for v in [false, true] {
        f.service
            .set_message_flag(&first, Flag::Flagged, v)
            .unwrap();
    }
    enter_recovery(&mut f, &first);
    let seen =
        f.db.query_row(
            "SELECT operation_version FROM flag_changes WHERE message_id=?1 AND flag='seen'",
            [&first],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    let latest = star(&f.db);
    assert!(0 < seen && seen < old && old < latest);
    assert!(replace(&mut f, &[]).unwrap());
    let key = recovery_key(&f, &first);
    assert!(
        !f.service
            .storage_mut()
            .discard_move_flag(&key, Flag::Flagged, old)
            .unwrap()
    );
    assert!(
        !f.service
            .storage_mut()
            .discard_move_flag(&key, Flag::Seen, latest)
            .unwrap()
    );
    assert!(
        f.service
            .storage_mut()
            .discard_move_flag(&key, Flag::Flagged, latest)
            .unwrap()
    );
    assert!(
        f.service
            .storage_mut()
            .discard_move_flag(&key, Flag::Seen, seen)
            .is_err()
    );
    let key = recovery_key(&f, &first);
    assert!(
        f.service
            .storage_mut()
            .discard_move_flag(&key, Flag::Seen, seen)
            .unwrap()
    );
    let key = recovery_key(&f, &first);
    let tx = f.db.transaction().unwrap();
    let release = || super::recovery::release_if_unused(&tx, &key, "t").unwrap();
    assert!(!release()); // Source state is still unknown.
    tx.execute(
        "UPDATE messages SET remote_state='deleted', body_retention='pinned' WHERE id=?1",
        [&first],
    )
    .unwrap();
    assert!(!release());
    tx.execute(
        "UPDATE messages SET body_retention='cache' WHERE id=?1",
        [&first],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO message_action_states VALUES (?1,'key','added','t')",
        [&first],
    )
    .unwrap();
    assert!(!release());
    tx.execute(
        "DELETE FROM message_action_states WHERE message_id=?1",
        [&first],
    )
    .unwrap();
    tx.execute("INSERT INTO message_reply_dismissals SELECT account_id,mailbox_source_id,'m:'||message_id_header,'t'
                FROM messages WHERE id=?1", [&first]).unwrap();
    assert!(!release());
    tx.execute(
        "DELETE FROM message_reply_dismissals WHERE account_id=?1",
        [&key.account],
    )
    .unwrap();
    assert!(release());
    tx.commit().unwrap();
    assert!(
        f.db.query_row(
            "SELECT unconfirmed=1 AND unresolved=0 AND confirmed=0 AND returned=0
      AND NOT EXISTS(SELECT 1 FROM folders WHERE move_retention=1)
      AND NOT EXISTS(SELECT 1 FROM message_move_resolutions)
      FROM message_move_batches WHERE batch_id=?1",
            [&key.batch],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
}

#[test]
fn landing_never_discards_an_independent_target_operation() {
    let mut f = setup();
    let first = id(&f, &f.inbox, 1);
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    let row = confirmed_row(&mut f, 51);
    let mut copy = record(1, false);
    copy.uid = 51;
    f.service.store_message_batch(&f.work, &[copy], 51).unwrap();
    let other = id(&f, &f.work, 51);
    f.service
        .set_message_flag(&other, crate::storage::Flag::Flagged, true)
        .unwrap();
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&row, super::settlement::Decision::Land(51))
            .unwrap(),
        super::settlement::Outcome::Unresolved
    );
    assert_eq!(id(&f, &f.work, 51), other);
    assert!(
        f.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM flag_changes WHERE message_id=?1) AND
         EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=?2 AND state='unresolved')",
            params![other, first],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
}

fn confirmed_row(f: &mut Fixture, uid: u32) -> super::PendingMove {
    use super::journal::{Command, Receipt};
    let mut rows = claim(f);
    assert_eq!(rows.len(), 1);
    rows[0].target_uid_validity = Some(if rows[0].target_folder_id == f.inbox.folder_id {
        10
    } else {
        20
    });
    rows[0].target_uid_next = Some(51);
    assert!(
        f.service
            .storage_mut()
            .prepare_move_command(&mut rows, Command::Move)
            .unwrap()
    );
    assert_eq!(
        f.service
            .storage_mut()
            .save_move_receipts(&mut rows, &[Receipt::Target(uid)])
            .unwrap(),
        [true]
    );
    rows.pop().unwrap()
}

#[test]
fn landing_transfers_pins_and_links_atomically_and_invalidates_both_old_bindings() {
    use super::settlement::{Decision, Outcome};
    let mut f = setup();
    let first = id(&f, &f.inbox, 1);
    let old_source = f.service.body_identity(&first).unwrap();
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    f.service
        .set_message_flag(&first, crate::storage::Flag::Flagged, true)
        .unwrap();
    let row = confirmed_row(&mut f, 51);
    let mut copy = record(1, false);
    copy.uid = 51;
    f.service.store_message_batch(&f.work, &[copy], 51).unwrap();
    let other = id(&f, &f.work, 51);
    let old_target = f.service.body_identity(&other).unwrap();
    let raw = b"Subject: Test\r\n\r\ncontract";
    let rendered = crate::mail::render::render_stored(raw, &other, false).unwrap();
    let blob = f.service.body_blobs().put(raw).unwrap();
    assert!(f.service.body_begin(&old_target).unwrap());
    assert!(
        f.service
            .body_commit(&old_target, &blob, &rendered)
            .unwrap()
    );
    assert!(f.service.offline_mark_pinned(&other).unwrap());
    f.db.execute(
        "INSERT INTO message_action_states VALUES (?1,'job','added','t')",
        [&other],
    )
    .unwrap();
    f.db.execute("INSERT INTO drafts(id,account_id,kind,source_email_id,to_addresses,cc_addresses,bcc_addresses,
        subject,body_text,created_at,updated_at,client_mutation_id,create_canonical)
        VALUES (?1,?2,'reply',?3,'[]','[]','[]','','','t','t',?1,'')",params![Uuid::new_v4().to_string(),f.inbox.account_id,other]).unwrap();
    f.db.execute_batch(
        "CREATE TRIGGER fail_land BEFORE UPDATE OF folder_id ON messages
         BEGIN SELECT RAISE(ABORT,'injected'); END;",
    )
    .unwrap();
    assert!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .is_err()
    );
    assert_eq!(id(&f, &f.work, 51), other);
    assert!(
        f.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM drafts WHERE source_email_id=?1)
        AND EXISTS(SELECT 1 FROM message_bodies WHERE message_id=?1)
        AND EXISTS(SELECT 1 FROM message_action_states WHERE message_id=?1)",
            [&other],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
    f.db.execute_batch("DROP TRIGGER fail_land").unwrap();
    let Outcome::Confirmed(change) = f
        .service
        .storage_mut()
        .settle_move(&row, Decision::Land(51))
        .unwrap()
    else {
        panic!("not landed")
    };
    assert_eq!(change.absorbed, Some((other.clone(), 0)));
    assert_eq!(change.message, first);
    assert_eq!(change.from.folder, f.inbox.folder_id);
    assert_eq!(change.to.folder, target);
    assert_eq!(change.to.version, change.from.version + 1);
    assert_eq!(id(&f, &f.work, 51), first);
    assert!(!f.service.body_begin(&old_source).unwrap());
    assert!(!f.service.body_begin(&old_target).unwrap());
    assert!(
        f.db.query_row(
            "SELECT body_retention='pinned' AND body_state='ready'
        AND EXISTS(SELECT 1 FROM drafts WHERE source_email_id=?1)
        AND EXISTS(SELECT 1 FROM message_action_states WHERE message_id=?1)
        AND EXISTS(SELECT 1 FROM message_bodies WHERE message_id=?1 AND raw_sha256=?2)
        FROM messages WHERE id=?1",
            params![first, blob.sha256],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
    assert_eq!(
        f.service
            .pending_flag_changes(&f.inbox.account_id, 10)
            .unwrap()[0]
            .uid,
        51
    );
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Stale
    );
}

#[test]
fn landing_rejects_old_attempts_and_defers_a_missing_cursor() {
    use super::settlement::{Decision, Outcome};
    let mut f = setup();
    let first = id(&f, &f.inbox, 1);
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    let old = claim(&mut f).pop().unwrap();
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&old, Decision::Refused)
            .unwrap(),
        Outcome::Retry
    );
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&old, Decision::Refused)
            .unwrap(),
        Outcome::Stale
    );
    let row = claim(&mut f).pop().unwrap();
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Return)
            .unwrap(),
        Outcome::Returned
    );
    schedule(&mut f, std::slice::from_ref(&first), &target);
    let current = confirmed_row(&mut f, 51);
    for decision in [
        Decision::Return,
        Decision::Land(51),
        Decision::Verify {
            reason: "unknown",
            pending: true,
            source_gone: true,
        },
    ] {
        assert_eq!(
            f.service.storage_mut().settle_move(&row, decision).unwrap(),
            Outcome::Stale
        );
    }
    f.db.execute(
        "DELETE FROM folder_sync_cursors WHERE folder_id=?1",
        [&target],
    )
    .unwrap();
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&current, Decision::Land(51))
            .unwrap(),
        Outcome::Pending
    );
    assert!(
        f.db.query_row(
            "SELECT receipt_uid=51 AND state='pending' AND step='moved'
        FROM message_move_resolutions WHERE message_id=?1",
            [&first],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
}

fn examine_work() -> (String, String) {
    ("EXAMINE \"Work\"".into(),"* 1 EXISTS\r\n* OK [UIDVALIDITY 20] x\r\n* OK [UIDNEXT 51] x\r\n{tag} OK [READ-ONLY] done\r\n".into())
}
fn select_source() -> (String, String) {
    ("SELECT \"INBOX\"".into(),"* 3 EXISTS\r\n* OK [PERMANENTFLAGS (\\Deleted \\Seen \\*)] x\r\n* OK [UIDVALIDITY 10] x\r\n{tag} OK [READ-WRITE] done\r\n".into())
}
fn command(request: &str, response: &str) -> (String, String) {
    (request.into(), format!("{response}{{tag}} OK done\r\n"))
}

#[tokio::test]
async fn durable_worker_counts_only_committed_mappings_not_header_candidates() {
    use crate::sync::writeback::move_worker::{MoveReport, push_moves};
    for mapped in [false, true] {
        let mut f = setup();
        let target = f.work.folder_id.clone();
        let ids: Vec<_> = (1..=3).map(|uid| id(&f, &f.inbox, uid)).collect();
        let batch = schedule(&mut f, &ids, &target);
        let rows = claim(&mut f);
        let mut script = vec![
            examine_work(),
            select_source(),
            command(
                "UID MOVE 1:3 \"Work\"",
                if mapped {
                    "* OK [COPYUID 20 1 51] moved\r\n"
                } else {
                    ""
                },
            ),
            examine_work(),
        ];
        if !mapped {
            script.push(command(
                "UID SEARCH UID 51:* HEADER Message-ID \"message-1@example.test\"",
                "* SEARCH 51\r\n",
            ));
        }
        script.push(command(
            "UID SEARCH UID 51:* HEADER Message-ID \"message-2@example.test\"",
            "* SEARCH 52 53\r\n",
        ));
        script.push(command(
            "UID SEARCH UID 51:* HEADER Message-ID \"message-3@example.test\"",
            "* SEARCH 12\r\n",
        ));
        let (mut session, server) =
            crate::imap::test_writable_session_with("IMAP4rev1 MOVE", script).await;
        let mut report = MoveReport::default();
        let service = std::sync::Mutex::new(f.service);
        push_moves(&mut session, &service, rows, &mut report)
            .await
            .unwrap();
        server.await.unwrap();
        assert_eq!(report.moved, usize::from(mapped));
        assert_eq!(report.pending, 3 - report.moved);
        assert!(
            f.db.query_row(
                "SELECT confirmed=?2 AND pending=3-?2 AND executing=0
           AND NOT EXISTS(SELECT 1 FROM message_moves) FROM message_move_batches WHERE batch_id=?1",
                params![batch.batch_id, mapped],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
        );
    }
}

#[tokio::test]
async fn durable_worker_copy_requires_two_exact_checks_before_removal() {
    use crate::sync::writeback::move_worker::{MoveReport, push_moves};
    let mut f = setup();
    let target = f.work.folder_id.clone();
    let first = id(&f, &f.inbox, 1);
    schedule(&mut f, std::slice::from_ref(&first), &target);
    let rows = claim(&mut f);
    let script = copy_script();
    let (mut session, server) =
        crate::imap::test_writable_session_with("IMAP4rev1 UIDPLUS", script).await;
    let mut report = MoveReport::default();
    push_moves(
        &mut session,
        &std::sync::Mutex::new(f.service),
        rows,
        &mut report,
    )
    .await
    .unwrap();
    server.await.unwrap();
    assert_eq!(report.moved, 1);
    assert!(
        f.db.query_row(
            "SELECT folder_id=?2 AND uid=51 FROM messages WHERE id=?1",
            params![first, target],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
}

fn copy_script() -> Vec<(String, String)> {
    vec![
        examine_work(),
        select_source(),
        (
            "UID COPY 1 \"Work\"".into(),
            "{tag} OK [COPYUID 20 1 51] saved\r\n".into(),
        ),
        examine_work(),
        command("UID SEARCH UID 51", "* SEARCH 51\r\n"),
        command(
            "UID FETCH 51 (UID FLAGS)",
            "* 2 FETCH (UID 51 FLAGS ())\r\n",
        ),
        select_source(),
        command("UID SEARCH UID 1", "* SEARCH 1\r\n"),
        command("UID FETCH 1 (UID FLAGS)", "* 1 FETCH (UID 1 FLAGS ())\r\n"),
        command("UID STORE 1 +FLAGS.SILENT (\\Deleted)", ""),
        command("UID SEARCH UID 1", "* SEARCH 1\r\n"),
        command(
            "UID FETCH 1 (UID FLAGS)",
            "* 1 FETCH (UID 1 FLAGS (\\Deleted))\r\n",
        ),
        command("UID EXPUNGE 1", "* 1 EXPUNGE\r\n"),
        command("UID SEARCH UID 1", "* SEARCH\r\n"),
    ]
}

#[tokio::test]
async fn durable_worker_reopens_each_copy_checkpoint_without_repeating_a_write() {
    use super::journal::Step;
    use crate::sync::writeback::move_worker::{MoveReport, push_moves};
    // Stop after the write but before completion, or on the first read
    // following a committed receipt. Reopening must never repeat that write.
    for (cut, step) in [
        (2, Step::Unknown),
        (3, Step::Copied),
        (9, Step::Marking),
        (10, Step::Marked),
        (12, Step::Expunging),
        (13, Step::Expunging),
    ] {
        let mut f = setup();
        let target = f.work.folder_id.clone();
        let first = id(&f, &f.inbox, 1);
        schedule(&mut f, std::slice::from_ref(&first), &target);
        let rows = claim(&mut f);
        let mut script = copy_script();
        script.truncate(cut + 1);
        script[cut].1 = "* BYE interrupted\r\n".into();
        let (mut session, server) =
            crate::imap::test_writable_session_with("IMAP4rev1 UIDPLUS", script).await;
        let mut report = MoveReport::default();
        let service = std::sync::Mutex::new(f.service);
        assert!(
            push_moves(&mut session, &service, rows, &mut report)
                .await
                .is_err()
        );
        server.await.unwrap();
        assert_eq!(report.moved, 0);
        drop(service);
        f.service =
            AccountService::open(f._directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let rows = claim(&mut f);
        assert_eq!(rows[0].progress.step, step, "cut={cut}");
        let full = copy_script();
        let mut resume = if cut == 2 {
            full[6..9].to_vec()
        } else {
            full[3..7].to_vec()
        };
        match cut {
            2 => (),
            3 => resume.extend_from_slice(&full[7..]),
            9 => resume.extend_from_slice(&full[10..12]),
            10 => resume.extend_from_slice(&full[10..]),
            _ => resume.push(full[13].clone()),
        }
        let (mut session, server) =
            crate::imap::test_writable_session_with("IMAP4rev1 UIDPLUS", resume).await;
        let service = std::sync::Mutex::new(f.service);
        push_moves(&mut session, &service, rows, &mut report)
            .await
            .unwrap();
        server.await.unwrap();
        assert_eq!(report.given_back, usize::from(cut == 2));
        assert_eq!(report.pending, usize::from(cut == 9));
        assert_eq!(report.moved, usize::from(!matches!(cut, 2 | 9)));
        assert!(
            f.db.query_row("SELECT NOT EXISTS(SELECT 1 FROM message_moves)", [], |r| {
                r.get::<_, bool>(0)
            })
            .unwrap()
        );
    }
}

#[tokio::test]
async fn durable_worker_stops_before_next_write_on_journal_failure() {
    use crate::sync::writeback::move_worker::{MoveReport, push_moves};
    for (step, count) in [
        ("copying", 2),
        ("copied", 3),
        ("marking", 9),
        ("marked", 10),
        ("expunging", 12),
        ("moved", 14),
    ] {
        let mut f = setup();
        let target = f.work.folder_id.clone();
        let first = id(&f, &f.inbox, 1);
        schedule(&mut f, std::slice::from_ref(&first), &target);
        let rows = claim(&mut f);
        f.db.execute_batch(&format!(
            "CREATE TRIGGER fail_write BEFORE UPDATE OF step ON message_moves
           WHEN NEW.step='{step}' BEGIN SELECT RAISE(ABORT,'injected'); END;"
        ))
        .unwrap();
        let mut script = copy_script();
        script.truncate(count);
        script.push(command(
            "LOGOUT",
            "* BYE closing
",
        ));
        let (mut session, server) =
            crate::imap::test_writable_session_with("IMAP4rev1 UIDPLUS", script).await;
        let mut report = MoveReport::default();
        let service = std::sync::Mutex::new(f.service);
        push_moves(&mut session, &service, rows, &mut report)
            .await
            .unwrap();
        assert_eq!(report.waiting, 1, "{step}");
        assert_eq!(report.moved, 0);
        let _ = session.logout().await;
        server.await.unwrap();
        assert!(
            f.db.query_row(
                "SELECT executing=1 AND confirmed=0 FROM message_move_batches",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
        );
    }
}

#[tokio::test]
async fn durable_worker_preserves_commits_across_split_failure_and_partial_no() {
    use crate::sync::writeback::move_worker::{MoveReport, push_moves};
    for split in [true, false] {
        let mut f = setup();
        let target = f.work.folder_id.clone();
        let ids = [id(&f, &f.inbox, 1), id(&f, &f.inbox, 3)];
        let batch = schedule(&mut f, &ids, &target);
        let rows = claim(&mut f);
        let mut script = vec![examine_work(), select_source()];
        if split {
            script.extend([
                command("UID MOVE 1 \"Work\"", "* OK [COPYUID 20 1 51] done\r\n"),
                examine_work(),
                select_source(),
                ("UID MOVE 3 \"Work\"".into(), "* BYE lost\r\n".into()),
            ]);
        } else {
            script.push((
                "UID MOVE 1,3 \"Work\"".into(),
                "* OK [COPYUID 20 1 51] part\r\n{tag} NO incomplete\r\n".into(),
            ));
            let full = copy_script();
            script.extend_from_slice(&full[3..7]);
            script.extend([
                command("UID SEARCH UID 1", "* SEARCH\r\n"),
                select_source(),
                command("UID SEARCH UID 3", ""),
            ]);
        }
        let (mut session, server) =
            crate::imap::test_writable_session_with("IMAP4rev1 MOVE", script).await;
        if split {
            session.use_contiguous_move_runs();
        }
        let mut report = MoveReport::default();
        let service = std::sync::Mutex::new(f.service);
        assert_eq!(
            push_moves(&mut session, &service, rows, &mut report)
                .await
                .is_err(),
            split
        );
        server.await.unwrap();
        assert_eq!(report.moved, 1);
        assert_eq!(report.pending, usize::from(!split));
        assert!(
            f.db.query_row(
                "SELECT confirmed=1 AND pending=1-?2 AND executing=?2
            FROM message_move_batches WHERE batch_id=?1",
                params![batch.batch_id, split],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
        );
    }
}

#[test]
fn pop3_relabel_restore_preserves_bytes_and_invalidates_the_original_callback() {
    let raw = b"Subject: Local original\r\n\r\nmail contents";
    let mut f = pop3_fixture(Some(raw));
    let id = &f.first;
    let original = f.service.body_identity(id).unwrap();
    let blob = f.service.body_blobs().put(raw).unwrap();
    let rendered = crate::mail::render::render_stored(raw, id, false).unwrap();
    assert!(!f.service.body_can_fetch_remote(&original).unwrap());
    let ledger: String =
        f.db.query_row(
            "SELECT id FROM pop3_uidl_state WHERE message_id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    f.service
        .pop3_relabel_uidl(
            &ledger,
            "renumbered",
            Some(400),
            None,
            "2026-10-31T00:00:01.000Z",
        )
        .unwrap();
    for target in [&f.trash, &f.inbox] {
        assert!(
            f.service
                .schedule_move(
                    std::slice::from_ref(id),
                    target,
                    super::MoveMode::All,
                    now(),
                    Duration::zero()
                )
                .unwrap()
                .immediate
        );
        let current = f.service.body_identity(id).unwrap();
        assert!(!f.service.body_current(&original).unwrap());
        assert!(!f.service.body_commit(&original, &blob, &rendered).unwrap());
        let cached = f.service.body_cache(&current).unwrap().unwrap();
        assert_eq!(f.service.body_blobs().read(&cached.raw).unwrap(), raw);
        assert!(
            f.service
                .claim_due_moves(&f.account_id, now())
                .unwrap()
                .0
                .is_empty()
        );
        assert_eq!(f.db.query_row("SELECT (SELECT count(*) FROM message_move_resolutions)+(SELECT count(*) FROM message_move_batches)",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    assert_eq!(ledger_of(&f, id), ("fetched".to_string(), None));
    assert!(
        f.db.query_row(
            "SELECT uidl='renumbered' AND message_id=?1 FROM pop3_uidl_state WHERE id=?2",
            params![id, ledger],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
}

#[tokio::test]
async fn graph_receipts_survive_mapping_failure_and_conflicting_ids_never_land() {
    use crate::{
        graph::{
            GraphClient,
            tests::{MockReply, create_test_graph_account, spawn_mock_graph},
        },
        sync::writeback::{
            move_worker::MoveReport,
            proxy_moves::{Provider, Stop},
        },
    };
    use std::sync::Mutex;
    let (base, requests) = spawn_mock_graph(|req, _| match req.path.as_str() {
        "/oauth/token" => MockReply::json(
            200,
            json!({"access_token":"token","token_type":"Bearer","expires_in":3600}),
        ),
        "/v1.0/me/messages/m1/move" => MockReply::json(201, json!({"id":"new","changeKey":"old"})),
        "/v1.0/me/messages/m2/move" => MockReply::empty(204),
        "/v1.0/me/messages/m3/move" => MockReply::empty(404),
        "/v1.0/me/messages/m4/move" | "/v1.0/me/messages/m5/move" => {
            MockReply::json(201, json!({"id":"duplicate"}))
        }
        "/v1.0/me/messages/m6/move" => MockReply::bytes(201, "application/json", b"{".to_vec()),
        _ => panic!("unexpected request"),
    })
    .await;
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();
    let account = create_test_graph_account(&mut service, &base);
    let (a, s) = (&account.id, &account.mailbox_source_id);
    let plan = service.graph_plan(a).unwrap().unwrap();
    let client = GraphClient::from_plan(&plan);
    let mut provider = Provider::Graph(&client);
    let mut folders = [
        folder("inbox", FolderRole::Inbox),
        folder("archive", FolderRole::Archive),
    ];
    for folder in &mut folders {
        folder.status = None;
    }
    service.store_folders(a, s, &folders).unwrap();
    let saved = service.mail_folders(a).unwrap();
    let target = |role| SyncTarget {
        account_id: a.clone(),
        mailbox_source_id: s.clone(),
        folder_id: saved.iter().find(|f| f.role == role).unwrap().id.clone(),
        uid_validity: crate::mail::PROXY_GENERATION.get(),
    };
    let inbox = target(FolderRole::Inbox);
    let dest = target(FolderRole::Archive);
    service.ensure_generation(&inbox, "2026-10-01").unwrap();
    let remote: Vec<_> = (1..=6).map(|i| (format!("m{i}"), None)).collect();
    let assigned = service.graph_assign(&inbox, &remote).unwrap().unwrap();
    let messages: Vec<_> = assigned
        .iter()
        .map(|item| record(item.uid, false))
        .collect();
    service.store_message_batch(&inbox, &messages, 6).unwrap();
    let ids: Vec<_> = assigned
        .iter()
        .map(|item| service.graph_message_id(&inbox, item.uid).unwrap().unwrap())
        .collect();
    let batch = service
        .schedule_move(
            &ids,
            &dest.folder_id,
            super::MoveMode::All,
            now(),
            Duration::zero(),
        )
        .unwrap();
    let rows = service.claim_due_moves(a, now()).unwrap().0;
    let db = Connection::open(dir.path().join("mailx.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER mapping_error BEFORE INSERT ON graph_items WHEN NEW.item_id='new' BEGIN SELECT RAISE(ABORT,'mapping failed'); END;").unwrap();
    let service = Arc::new(Mutex::new(service));
    let mut report = MoveReport::default();
    assert_eq!(
        provider.push(&service, a, s, rows, &mut report).await,
        Err(Stop::Disconnected)
    );
    assert_eq!(
        (
            report.moved,
            report.pending,
            report.unresolved,
            report.waiting
        ),
        (0, 3, 2, 1)
    );
    drop(service);
    db.execute_batch("DROP TRIGGER mapping_error").unwrap();
    let mut reopened = AccountService::open(dir.path(), secrets).unwrap();
    let rows = reopened.claim_due_moves(a, now()).unwrap().0;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].progress.remote_id.as_deref(), Some("new"));
    assert_eq!(rows[0].progress.change_key.as_deref(), Some("old"));
    // Simulate sync getting to the target first while the client was down.
    let synced = reopened
        .graph_assign(&dest, &[("new".into(), Some("newer".into()))])
        .unwrap()
        .unwrap();
    let uid = synced[0].uid;
    let service = Arc::new(Mutex::new(reopened));
    provider
        .push(&service, a, s, rows, &mut report)
        .await
        .unwrap();
    assert_eq!(report.moved, 1);
    let guard = service.lock().unwrap();
    assert_eq!(
        guard
            .graph_item(&dest, uid)
            .unwrap()
            .unwrap()
            .change_key
            .as_deref(),
        Some("newer")
    );
    assert_eq!(
        guard.graph_message_id(&dest, uid).unwrap().as_ref(),
        Some(&ids[0])
    );
    assert!(db.query_row("SELECT executing=0 AND confirmed=1 AND pending=3 AND unresolved=2 FROM message_move_batches WHERE batch_id=?1",[batch.batch_id],|r|r.get::<_,bool>(0)).unwrap());
    assert_eq!(
        requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.ends_with("/move"))
            .count(),
        6
    );
}

fn original_for_copy() -> (Fixture, super::recovery::RecoveryKey, String) {
    let mut f = setup();
    let msg = id(&f, &f.inbox, 1);
    let identity = f.service.body_identity(&msg).unwrap();
    let bytes = b"From: Alice <alice@example.test>\r\nSubject: local\r\n\r\noriginal";
    let blob = f.service.body_blobs().put(bytes).unwrap();
    let rendered = crate::mail::render::render_stored(bytes, &msg, false).unwrap();
    assert!(f.service.body_begin(&identity).unwrap());
    assert!(f.service.body_commit(&identity, &blob, &rendered).unwrap());
    enter_recovery(&mut f, &msg);
    let key = recovery_key(&f, &msg);
    let target = f
        .service
        .storage_mut()
        .create_local_folder("Saved", None)
        .unwrap();
    (f, key, target.id)
}

#[test]
fn recovery_copy_survives_lost_reply_closed_batch_and_deleted_copy() {
    use super::recovery::CopyResult;
    let (mut f, key, folder) = original_for_copy();
    let request = Uuid::new_v4().to_string();
    let storage = f.service.storage_mut();
    let prepare = |storage: &super::Storage| {
        storage
            .prepare_recovery_copy(key.clone(), &folder, &request)
            .unwrap()
    };
    let first = prepare(storage);
    let parallel = prepare(storage);
    let saved = storage.commit_recovery_copy(&first).unwrap();
    let CopyResult::Saved(ref id) = saved else {
        panic!("missing copy")
    };
    assert_eq!(storage.commit_recovery_copy(&parallel).unwrap(), saved);
    assert!(
        storage
            .prepare_recovery_copy(key.clone(), "other", &request)
            .is_err()
    );
    let mut foreign = key.clone();
    foreign.account = "foreign".into();
    assert!(
        storage
            .prepare_recovery_copy(foreign, &folder, &request)
            .is_err()
    );
    assert!(storage.verified_move_original(&key).is_ok());
    assert!(f.db.query_row("SELECT total_count=1 AND unread_count=1 AND EXISTS(SELECT 1 FROM messages m
        JOIN message_bodies b ON b.message_id=m.id WHERE m.id=?1 AND m.body_retention='authoritative'
        AND m.sync_link_state='local_only' AND b.raw_sha256=(SELECT raw_sha256 FROM message_bodies WHERE message_id=?2))
        FROM folders WHERE id=?3",params![id,key.message,folder],|r|r.get::<_,bool>(0)).unwrap());
    f.db.execute("DELETE FROM messages WHERE id=?1", [&key.message])
        .unwrap();
    f.db.execute(
        "DELETE FROM message_move_batches WHERE batch_id=?1",
        [&key.batch],
    )
    .unwrap();
    drop(f.service);
    let mut reopened =
        AccountService::open(f._directory.path(), Arc::new(MemorySecrets::default())).unwrap();
    let current = reopened.body_identity(id).unwrap();
    let cached = reopened.body_cache(&current).unwrap().unwrap();
    assert!(
        reopened
            .body_blobs()
            .read(&cached.raw)
            .unwrap()
            .ends_with(b"original")
    );
    let storage = reopened.storage_mut();
    assert_eq!(
        storage.commit_recovery_copy(&prepare(storage)).unwrap(),
        saved
    );
    storage.delete_local_folder(&folder).unwrap();
    assert_eq!(
        storage.commit_recovery_copy(&prepare(storage)).unwrap(),
        CopyResult::Removed
    );
    f.db.execute("DELETE FROM messages WHERE id=?1", [id])
        .unwrap();
    assert_eq!(
        storage.commit_recovery_copy(&first).unwrap(),
        CopyResult::Removed
    );
    assert_eq!(
        f.db.query_row("SELECT COUNT(*) FROM move_recovery_copies", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn recovery_copy_rolls_back_every_boundary_and_rechecks_the_original() {
    for fault in ["begin", "write", "commit", "stale"] {
        let (mut f, key, target) = original_for_copy();
        let storage = f.service.storage_mut();
        let copy = storage
            .prepare_recovery_copy(key.clone(), &target, &Uuid::new_v4().to_string())
            .unwrap();
        storage.db.execute_batch(match fault {
           "begin"=>"PRAGMA query_only=ON;",
           "write"=>"CREATE TEMP TRIGGER fail BEFORE INSERT ON move_recovery_copies BEGIN SELECT RAISE(ABORT,'write failed'); END;",
           "commit"=>"CREATE TABLE deferred_failure(id TEXT REFERENCES accounts(id) DEFERRABLE INITIALLY DEFERRED);
                    CREATE TEMP TRIGGER fail AFTER INSERT ON move_recovery_copies BEGIN INSERT INTO deferred_failure VALUES('missing'); END;",
           _=>"UPDATE message_bodies SET is_partial=1;",
        }).unwrap();
        assert!(storage.commit_recovery_copy(&copy).is_err(), "{fault}");
        assert!(storage.db.is_autocommit());
        assert_eq!(
            storage
                .db
                .query_row("PRAGMA synchronous", [], |r| r.get::<_, u32>(0))
                .unwrap(),
            1
        );
        assert!(f.db.query_row("SELECT total_count=0 AND unread_count=0 AND NOT EXISTS(SELECT 1 FROM messages WHERE folder_id=?1)
            AND NOT EXISTS(SELECT 1 FROM move_recovery_copies) AND EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=?2)
            FROM folders WHERE id=?1",params![target,key.message],|r|r.get::<_,bool>(0)).unwrap());
        if fault == "stale" {
            assert!(
                storage
                    .prepare_recovery_copy(key, &target, &Uuid::new_v4().to_string())
                    .is_err()
            );
            continue;
        }
        storage
            .db
            .execute_batch("PRAGMA query_only=OFF; DROP TRIGGER IF EXISTS temp.fail;")
            .unwrap();
        assert!(matches!(
            storage.commit_recovery_copy(&copy).unwrap(),
            super::recovery::CopyResult::Saved(_)
        ));
    }
}

fn checks(f: &Fixture) -> Vec<super::checks::Check> {
    f.service
        .storage()
        .move_checks(&f.inbox.account_id, &f.inbox.mailbox_source_id, "")
        .unwrap()
}

#[test]
fn checks_spend_one_valid_attempt_and_coalesce_manual_and_sync_replays() {
    use super::{checks::Observation::*, settlement::Outcome};
    let mut f = setup();
    let message = id(&f, &f.inbox, 1);
    f.service
        .set_message_flag(&message, crate::storage::Flag::Flagged, true)
        .unwrap();
    enter_recovery(&mut f, &message);
    assert!(claim(&mut f).is_empty());
    let check = checks(&f).pop().unwrap();
    assert_eq!(checks(&f), std::slice::from_ref(&check));
    drop(f.service);
    f.service =
        AccountService::open(f._directory.path(), Arc::new(MemorySecrets::default())).unwrap();
    assert_eq!(checks(&f), std::slice::from_ref(&check));
    assert_eq!(
        f.service
            .storage_mut()
            .finish_move_check(&check, Inconclusive)
            .unwrap(),
        Outcome::Unresolved
    );
    assert!(checks(&f).is_empty());
    assert_eq!(
        f.service
            .storage_mut()
            .finish_move_check(&check, SourceUsable)
            .unwrap(),
        Outcome::Stale
    );
    f.service
        .store_message_batch(&f.inbox, &[record(1, false)], 3)
        .unwrap();
    let check = checks(&f).pop().unwrap();
    assert_eq!(
        f.service
            .storage_mut()
            .finish_move_check(&check, Inconclusive)
            .unwrap(),
        Outcome::Unresolved
    );
    f.service
        .store_message_batch(&f.inbox, &[record(1, false)], 3)
        .unwrap();
    assert!(checks(&f).is_empty());
    let key = recovery_key(&f, &message);
    assert!(f.service.storage_mut().request_move_check(&key).unwrap());
    assert!(!f.service.storage_mut().request_move_check(&key).unwrap());
    let check = checks(&f).pop().unwrap();
    assert_eq!(
        f.service
            .storage_mut()
            .finish_move_check(&check, SourceUsable)
            .unwrap(),
        Outcome::Returned
    );
    assert!(checks(&f).is_empty());
    assert_eq!(
        f.service.get_email(&message).unwrap().summary.folder_id,
        f.inbox.folder_id
    );
    let flags = f
        .service
        .pending_flag_changes(&f.inbox.account_id, 10)
        .unwrap();
    assert_eq!(flags.len(), 1);
    assert_eq!(flags[0].uid, 1);
    assert!(f.db.query_row("SELECT returned=1 AND pending=0 AND unresolved=0 AND confirmed=0 FROM message_move_batches",[],|r|r.get::<_,bool>(0)).unwrap());
}

#[test]
fn checks_wait_for_target_cursor_and_only_release_flags_after_exact_landing() {
    use super::{
        checks::Observation::*,
        settlement::{Decision, Outcome},
    };
    let mut f = setup();
    let message = id(&f, &f.inbox, 1);
    let folder = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&message), &folder);
    f.service
        .set_message_flag(&message, crate::storage::Flag::Flagged, true)
        .unwrap();
    let row = confirmed_row(&mut f, 51);
    f.db.execute(
        "DELETE FROM folder_sync_cursors WHERE folder_id=?1",
        [&folder],
    )
    .unwrap();
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Pending
    );
    let evidence = SourceAbsent {
        target_verified: true,
    };
    let check = checks(&f).pop().unwrap();
    assert_eq!(
        f.service
            .storage_mut()
            .finish_move_check(&check, evidence.clone())
            .unwrap(),
        Outcome::Unresolved
    );
    assert!(checks(&f).is_empty());
    assert!(
        f.service
            .pending_flag_changes(&f.inbox.account_id, 10)
            .unwrap()
            .is_empty()
    );
    f.service.ensure_generation(&f.work, "2026-09-01").unwrap();
    let late = checks(&f).pop().unwrap();
    let mut synced = record(1, false);
    synced.uid = 51;
    f.service
        .store_message_batch(&f.work, &[synced], 51)
        .unwrap();
    let other = id(&f, &f.work, 51);
    assert_eq!(
        f.service
            .storage_mut()
            .finish_move_check(&late, evidence.clone())
            .unwrap(),
        Outcome::Stale
    );
    let check = checks(&f).pop().unwrap();
    let Outcome::Confirmed(change) = f
        .service
        .storage_mut()
        .finish_move_check(&check, evidence.clone())
        .unwrap()
    else {
        panic!("did not land")
    };
    assert_eq!(change.absorbed, Some((other, 0)));
    assert_eq!(change.from.version, row.progress.position);
    assert!(change.to.version > change.from.version);
    assert_eq!(id(&f, &f.work, 51), message);
    assert!(checks(&f).is_empty());
    let flags = f
        .service
        .pending_flag_changes(&f.inbox.account_id, 10)
        .unwrap();
    assert_eq!(flags.len(), 1);
    assert_eq!(
        (
            flags[0].folder_id.as_str(),
            flags[0].uid,
            flags[0].position_version
        ),
        (folder.as_str(), 51, change.to.version)
    );
    assert_eq!(
        f.service
            .storage_mut()
            .finish_move_check(&check, evidence)
            .unwrap(),
        Outcome::Stale
    );
    assert!(f.db.query_row("SELECT confirmed=1 AND pending=0 AND unresolved=0 AND returned=0 FROM message_move_batches",[],|r|r.get::<_,bool>(0)).unwrap());
}

#[test]
fn move_pages_snapshot_both_queues_and_one_notice_across_sessions() {
    use super::checks::Observation;
    use crate::{MoveBatchKey, MoveBatchQuery, MoveDetailQuery, MoveItemState};
    let mut f = setup();
    let account_id = f.inbox.account_id.clone();
    let first = id(&f, &f.inbox, 1);
    let second = id(&f, &f.inbox, 2);
    f.service
        .set_message_flag(&first, crate::storage::Flag::Flagged, true)
        .unwrap();
    f.db.execute(
        "UPDATE flag_changes SET operation_version=9007199254740993",
        [],
    )
    .unwrap();
    let target = f.work.folder_id.clone();
    let batch_id = schedule(&mut f, &[first.clone(), second], &target).batch_id;
    let row = claim(&mut f)
        .into_iter()
        .find(|m| m.message_id == first)
        .unwrap();
    let tx = f.db.transaction().unwrap();
    assert!(super::journal::handoff(&tx, &row, "unknown", true, false).unwrap());
    tx.commit().unwrap();
    let q = MoveBatchQuery {
        account_id: account_id.clone(),
        before: None,
    };
    let batch = f
        .service
        .storage()
        .move_batches(&q)
        .unwrap()
        .batches
        .remove(0);
    assert_eq!(
        (
            batch.executing,
            batch.pending,
            batch.total,
            batch.needs_notice
        ),
        (1, 1, 2, false)
    );
    let mut key = MoveBatchKey {
        account_id,
        batch_id,
        version: batch.version,
    };
    let detail = |batch| MoveDetailQuery { batch, after: None };
    let page = f
        .service
        .storage()
        .move_details(&detail(key.clone()))
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(
        page.items
            .iter()
            .any(|i| matches!(i.state, MoveItemState::Executing))
    );
    let item = page.items.iter().find(|i| i.email_id == first).unwrap();
    assert_eq!(item.flags[0].operation, "9007199254740993");
    assert!(!item.has_body);
    assert!(!f.service.storage_mut().claim_move_notice(&key).unwrap());
    let check = checks(&f).remove(0);
    f.service
        .storage_mut()
        .finish_move_check(&check, Observation::Inconclusive)
        .unwrap();
    assert!(
        f.service
            .storage()
            .move_details(&detail(key.clone()))
            .is_err()
    );
    assert!(!f.service.storage_mut().claim_move_notice(&key).unwrap());
    let batch = f
        .service
        .storage()
        .move_batches(&q)
        .unwrap()
        .batches
        .remove(0);
    assert!(batch.needs_notice);
    key.version = batch.version;
    let mut other = key.clone();
    other.account_id = "other".into();
    assert!(
        f.service
            .storage()
            .move_details(&detail(other.clone()))
            .is_err()
    );
    assert!(!f.service.storage_mut().claim_move_notice(&other).unwrap());
    let session = std::sync::Mutex::new(f.service);
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let task = scope.spawn(|| {
            barrier.wait();
            session
                .lock()
                .unwrap()
                .storage_mut()
                .claim_move_notice(&key)
                .unwrap()
        });
        barrier.wait();
        let won = session
            .lock()
            .unwrap()
            .storage_mut()
            .claim_move_notice(&key)
            .unwrap();
        assert_ne!(won, task.join().unwrap());
    });
    drop(session);
    let reopened = crate::storage::Storage::open(f._directory.path()).unwrap();
    let latest = reopened.move_batches(&q).unwrap().batches.remove(0);
    assert!(!latest.needs_notice);
    assert_eq!(
        (latest.executing, latest.unresolved, latest.total),
        (1, 1, 2)
    );
    key.version = latest.version;
    assert_eq!(reopened.move_details(&detail(key)).unwrap().items.len(), 2);
}

#[test]
fn move_history_pages_keep_all_active_and_unclaimed_over_the_cap() {
    let mut f = setup();
    let first = id(&f, &f.inbox, 1);
    enter_recovery(&mut f, &first);
    f.db.execute("WITH RECURSIVE nums(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM nums WHERE i<143)
        INSERT INTO message_move_batches(batch_id,account_id,mailbox_source_id,total,executing,confirmed,returned,updated_at)
        SELECT printf('b%03d',i),?1,?2,1,0,i>0,i=0,'2026-01-01T00:00:00.000Z' FROM nums",
        params![f.inbox.account_id,f.inbox.mailbox_source_id]).unwrap();
    let mut after = String::new();
    let mut longest = std::time::Duration::ZERO;
    loop {
        let start = std::time::Instant::now();
        let next = f.service.storage_mut().trim_move_history(&after).unwrap();
        longest = longest.max(start.elapsed());
        let Some(next) = next else {
            break;
        };
        after = next;
    }
    eprintln!("Longest move expiry slice: {longest:?}");
    let mut q = crate::MoveBatchQuery {
        account_id: f.inbox.account_id.clone(),
        before: None,
    };
    let mut ids = std::collections::HashSet::new();
    loop {
        let page = f.service.storage().move_batches(&q).unwrap();
        for b in page.batches {
            assert_eq!(
                b.total,
                b.confirmed
                    + b.executing
                    + b.unconfirmed
                    + b.returned
                    + b.cancelled
                    + b.pending
                    + b.unresolved
            );
            assert!(ids.insert(b.batch_id));
        }
        if page.next.is_none() {
            break;
        }
        q.before = page.next;
    }
    assert_eq!(ids.len(), 102);
    assert!(ids.contains("b000") && ids.contains("b044") && !ids.contains("b043"));
    assert!(ids.contains(&recovery_key(&f, &first).batch));
}

#[test]
fn explicit_pin_clear_is_scoped_and_keeps_the_saved_copy_and_pending_intents() {
    let (mut f, key, target) = original_for_copy();
    f.db.execute(
        "UPDATE messages SET body_retention='pinned' WHERE id=?1",
        [&key.message],
    )
    .unwrap();
    f.db.execute("INSERT INTO flag_changes(message_id,flag,wanted,state,attempts,created_at,updated_at,operation_version)
        VALUES (?1,'seen',1,'pending',0,'t','t',9)",[&key.message]).unwrap();
    let storage = f.service.storage_mut();
    let copy = storage
        .prepare_recovery_copy(key.clone(), &target, &Uuid::new_v4().to_string())
        .unwrap();
    let super::recovery::CopyResult::Saved(id) = storage.commit_recovery_copy(&copy).unwrap()
    else {
        panic!()
    };
    let mut wrong = key.clone();
    wrong.version += 1;
    assert!(storage.clear_move_pin(&wrong).is_err());
    let (blob, raw) = storage.verified_move_original(&key).unwrap();
    assert!(storage.clear_move_pin(&key).unwrap());
    assert!(storage.clear_move_pin(&key).is_err());
    assert_eq!(storage.blobs.read(&blob).unwrap(), raw);
    assert!(f.db.query_row("SELECT EXISTS(SELECT 1 FROM message_bodies WHERE message_id=?1 AND raw_sha256=?2)
        AND NOT EXISTS(SELECT 1 FROM message_bodies WHERE message_id=?3)
        AND EXISTS(SELECT 1 FROM flag_changes WHERE message_id=?3 AND operation_version=9)
        AND EXISTS(SELECT 1 FROM messages WHERE id=?3 AND body_retention='cache' AND id IN (SELECT message_id FROM message_move_resolutions))",
        params![id,blob.sha256,key.message], |r|r.get::<_,bool>(0)).unwrap());
}

#[test]
fn recovery_rechecks_the_last_draft_link_but_never_guesses_a_missing_source() {
    for gone in [false, true] {
        let mut f = setup();
        let message = id(&f, &f.inbox, 1);
        let draft = Uuid::new_v4().to_string();
        f.db.execute("INSERT INTO drafts(id,account_id,kind,source_email_id,to_addresses,cc_addresses,bcc_addresses,subject,body_text,created_at,updated_at,client_mutation_id,create_canonical)
            VALUES (?1,?2,'reply',?3,'[]','[]','[]','keep','text','t','t',?1,'')",params![draft,f.inbox.account_id,message]).unwrap();
        enter_recovery(&mut f, &message);
        let check = checks(&f).pop().unwrap();
        let observation = if gone {
            super::checks::Observation::SourceAbsent {
                target_verified: false,
            }
        } else {
            super::checks::Observation::Inconclusive
        };
        f.service
            .storage_mut()
            .finish_move_check(&check, observation)
            .unwrap();
        let key = recovery_key(&f, &message);
        f.service.storage().draft_delete(&draft).unwrap();
        assert!(f.db.query_row("SELECT unresolved=1-?2 AND unconfirmed=?2 AND confirmed=0 AND returned=0
            AND result_version>?3 AND (SELECT count(*) FROM messages WHERE id=?4 AND id IN (SELECT message_id FROM message_move_resolutions))=1-?2
            FROM message_move_batches WHERE batch_id=?1", params![key.batch,gone,key.version,message], |r|r.get::<_,bool>(0)).unwrap());
    }
}

#[test]
fn recovery_unlinks_only_an_existing_action_in_the_current_batch() {
    let mut f = setup();
    let message = id(&f, &f.inbox, 1);
    for item in ["a", "b"] {
        f.db.execute(
            "INSERT INTO message_action_states VALUES (?1,?2,'added','t')",
            params![message, item],
        )
        .unwrap();
    }
    enter_recovery(&mut f, &message);
    let check = checks(&f).pop().unwrap();
    f.service
        .storage_mut()
        .finish_move_check(
            &check,
            super::checks::Observation::SourceAbsent {
                target_verified: false,
            },
        )
        .unwrap();
    let key = recovery_key(&f, &message);
    assert!(
        f.service
            .action_state_set(&message, "a", crate::ActionItemStatus::Pending)
            .is_err()
    );
    assert!(
        f.service
            .storage_mut()
            .unlink_move_action(&key, "other")
            .is_err()
    );
    f.service
        .storage_mut()
        .unlink_move_action(&key, "a")
        .unwrap();
    assert!(
        f.service
            .storage_mut()
            .unlink_move_action(&key, "b")
            .is_err()
    );
    let key = recovery_key(&f, &message);
    f.db.execute_batch("CREATE TRIGGER fail_close BEFORE DELETE ON messages BEGIN SELECT RAISE(ABORT, 'mock'); END;").unwrap();
    assert!(
        f.service
            .storage_mut()
            .unlink_move_action(&key, "b")
            .is_err()
    );
    f.db.execute_batch("DROP TRIGGER fail_close").unwrap();
    f.service
        .storage_mut()
        .unlink_move_action(&key, "b")
        .unwrap();
    assert!(f.db.query_row("SELECT unresolved=0 AND unconfirmed=1 AND NOT EXISTS(SELECT 1 FROM messages WHERE id=?1)
        FROM message_move_batches WHERE batch_id=?2",params![message,key.batch],|r|r.get::<_,bool>(0)).unwrap());
}

#[test]
fn recovery_maintenance_checks_shared_organization_and_preserves_conflicts() {
    let mut f = setup();
    let mut ids = vec![];
    for uid in 1..=3 {
        let message = id(&f, &f.inbox, uid);
        enter_recovery(&mut f, &message);
        let check = checks(&f).pop().unwrap();
        f.service
            .storage_mut()
            .finish_move_check(
                &check,
                super::checks::Observation::SourceAbsent {
                    target_verified: false,
                },
            )
            .unwrap();
        ids.push(message);
    }
    f.db.execute("INSERT INTO message_reply_dismissals SELECT account_id,mailbox_source_id,'m:'||message_id_header,'t' FROM messages WHERE id=?1",[&ids[0]]).unwrap();
    f.db.execute(
        "UPDATE message_move_resolutions SET reason='target_conflict' WHERE message_id=?1",
        [&ids[1]],
    )
    .unwrap();
    let mut cursor = String::new();
    let mut released = Vec::new();
    for _ in 0..4 {
        let (next, changed) = f
            .service
            .storage_mut()
            .release_unlinked_moves(&cursor, std::time::Duration::ZERO)
            .unwrap();
        released.extend(changed);
        if let Some(id) = next {
            cursor = id;
        } else {
            break;
        }
    }
    assert_eq!(released, [f.inbox.account_id.clone()]);
    f.db.execute(
        "DELETE FROM message_reply_dismissals WHERE account_id=?1",
        [&f.inbox.account_id],
    )
    .unwrap();
    let (_, changed) = f
        .service
        .storage_mut()
        .release_unlinked_moves("", std::time::Duration::from_millis(15))
        .unwrap();
    assert_eq!(changed, [f.inbox.account_id]);
    let left: String =
        f.db.query_row("SELECT message_id FROM message_move_resolutions", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(left, ids[1]);
    assert_eq!(
        f.db.query_row(
            "SELECT sum(unconfirmed) FROM message_move_batches",
            [],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        2
    );
}

#[tokio::test]
async fn split_receipts_claiming_one_destination_never_delete_either_source() {
    use crate::sync::writeback::move_worker::{MoveReport, push_moves};
    for verb in ["COPY", "MOVE"] {
        let mut f = setup();
        let ids = [id(&f, &f.inbox, 1), id(&f, &f.inbox, 3)];
        let target = f.work.folder_id.clone();
        schedule(&mut f, &ids, &target);
        let rows = claim(&mut f);
        let mut script = vec![];
        for uid in [1, 3] {
            script.extend([
                examine_work(),
                select_source(),
                command(
                    &format!("UID {verb} {uid} \"Work\""),
                    &format!("* OK [COPYUID 20 {uid} 51] done\r\n"),
                ),
            ]);
        }
        let caps = if verb == "COPY" {
            "IMAP4rev1 UIDPLUS"
        } else {
            "IMAP4rev1 MOVE UIDPLUS"
        };
        let (mut session, server) = crate::imap::test_writable_session_with(caps, script).await;
        session.use_contiguous_move_runs();
        let mut report = MoveReport::default();
        push_moves(
            &mut session,
            &std::sync::Mutex::new(f.service),
            rows,
            &mut report,
        )
        .await
        .unwrap();
        server.await.unwrap();
        assert_eq!((report.moved, report.unresolved, report.waiting), (0, 2, 0));
        assert_eq!(
            f.db.query_row(
                "SELECT count(*) FROM messages WHERE id IN (SELECT message_id FROM message_move_resolutions)",
                [],
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
            2
        );
    }
}

#[tokio::test]
async fn restart_after_receipt_only_reads_and_requires_the_same_generation() {
    use crate::sync::writeback::move_worker::{MoveReport, push_moves};
    for changed in [false, true] {
        let mut f = setup();
        let target = f.work.folder_id.clone();
        let first = id(&f, &f.inbox, 1);
        schedule(&mut f, &[first], &target);
        confirmed_row(&mut f, 51);
        drop(f.service);
        f.service =
            AccountService::open(f._directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let rows = claim(&mut f);
        let full = copy_script();
        let mut script = if changed {
            let mut target = examine_work();
            target.1 = target.1.replace("UIDVALIDITY 20", "UIDVALIDITY 21");
            vec![target, select_source()]
        } else {
            full[3..7].to_vec()
        };
        script.push(full[13].clone());
        let (mut session, server) =
            crate::imap::test_writable_session_with("IMAP4rev1 MOVE UIDPLUS", script).await;
        let mut report = MoveReport::default();
        push_moves(
            &mut session,
            &std::sync::Mutex::new(f.service),
            rows,
            &mut report,
        )
        .await
        .unwrap();
        server.await.unwrap();
        assert_eq!(report.moved, usize::from(!changed));
        assert_eq!(report.unresolved, usize::from(changed));
    }
}

#[tokio::test]
async fn durable_worker_respects_capabilities_refusals_and_noncontiguous_uids() {
    use crate::sync::writeback::move_worker::{MoveReport, push_moves};
    let mut read_only = select_source();
    read_only.1 = read_only.1.replace("READ-WRITE", "READ-ONLY");
    for (caps, script, expected) in [
        ("IMAP4rev1", vec![], (0, 2, 0)),
        ("IMAP4rev1 MOVE", vec![examine_work(), read_only], (0, 0, 2)),
        (
            "IMAP4rev1 MOVE",
            vec![(examine_work().0, "{tag} NO denied\r\n".into())],
            (0, 0, 2),
        ),
        (
            "IMAP4rev1 MOVE",
            vec![
                examine_work(),
                select_source(),
                command(
                    "UID MOVE 1,3 \"Work\"",
                    "* OK [COPYUID 20 1,3 51,53] moved\r\n",
                ),
            ],
            (2, 0, 0),
        ),
    ] {
        let mut f = setup();
        let ids = [id(&f, &f.inbox, 1), id(&f, &f.inbox, 3)];
        let target = f.work.folder_id.clone();
        schedule(&mut f, &ids, &target);
        let rows = claim(&mut f);
        let (mut session, server) = crate::imap::test_writable_session_with(caps, script).await;
        let mut report = MoveReport::default();
        push_moves(
            &mut session,
            &std::sync::Mutex::new(f.service),
            rows,
            &mut report,
        )
        .await
        .unwrap();
        server.await.unwrap();
        assert_eq!((report.moved, report.given_back, report.waiting), expected);
        for (i, message) in ids.iter().enumerate() {
            let uid = 1 + 2 * i as u32 + if report.moved == 2 { 50 } else { 0 };
            assert!(
                f.db.query_row(
                    "SELECT uid=?2 FROM messages WHERE id=?1",
                    params![message, uid],
                    |r| r.get::<_, bool>(0)
                )
                .unwrap()
            );
        }
        assert_eq!(f.db.query_row("SELECT count(*) FROM message_moves WHERE attempts=1 AND step='unsent' AND attempt_id IS NULL", [],|r|r.get::<_,u32>(0)).unwrap() as usize, report.waiting);
    }
}

#[test]
fn verification_adjusts_the_count_of_an_absorbed_copy_for_the_latest_seen_intent() {
    use super::checks::Observation;
    for read in [false, true] {
        let mut f = setup();
        let first = id(&f, &f.inbox, 1);
        let target = f.work.folder_id.clone();
        schedule(&mut f, std::slice::from_ref(&first), &target);
        f.service
            .set_message_flag(&first, crate::storage::Flag::Seen, read)
            .unwrap();
        let row = confirmed_row(&mut f, 51);
        f.service
            .storage_mut()
            .settle_move(
                &row,
                Decision::Verify {
                    reason: "inconclusive",
                    pending: true,
                    source_gone: false,
                },
            )
            .unwrap();
        let mut copy = record(1, !read);
        copy.uid = 51;
        f.service.store_message_batch(&f.work, &[copy], 51).unwrap();
        f.service
            .storage_mut()
            .update_folder_counts(
                &f.work.account_id,
                &f.work.mailbox_source_id,
                &target,
                read.into(),
                2,
            )
            .unwrap();
        assert_eq!(unread(&f, &f.work), i64::from(read));
        let check = checks(&f).pop().unwrap();
        assert!(matches!(
            f.service
                .storage_mut()
                .finish_move_check(
                    &check,
                    Observation::SourceAbsent {
                        target_verified: true
                    }
                )
                .unwrap(),
            Outcome::Confirmed(_)
        ));
        assert_eq!(unread(&f, &f.work), i64::from(!read));
    }
}

#[test]
fn reliable_content_conflict_blocks_move_despite_valid_receipt_and_equal_headers() {
    use crate::mail::compatibility::ProviderIdentity::EmailId;
    let mut f = setup();
    let first = id(&f, &f.inbox, 1);
    let target = f.work.folder_id.clone();
    let mut row = record(1, false);
    row.provider_identity = Some(EmailId("Case".into()));
    f.service
        .store_message_batch(&f.inbox, &[row.clone()], 3)
        .unwrap();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    row.uid = 51;
    row.provider_identity = Some(EmailId("case".into()));
    f.service.store_message_batch(&f.work, &[row], 51).unwrap();
    let other = id(&f, &f.work, 51);
    let receipt = confirmed_row(&mut f, 51);
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&receipt, Decision::Land(51))
            .unwrap(),
        Outcome::Unresolved
    );
    assert_eq!(id(&f, &f.work, 51), other);
    assert_eq!(
        f.db.query_row(
            "SELECT count(*) FROM messages WHERE id=?1 AND id IN (SELECT message_id FROM message_move_resolutions)",
            [first],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn gmail_label_before_uidnext_needs_a_unique_object_and_absent_source() {
    use super::{
        checks::Observation,
        journal::{Command, Receipt},
    };
    use crate::mail::compatibility::ProviderIdentity::{EmailId, Gmail};
    for (gmail, duplicates, absent) in [
        (true, false, true),
        (true, false, false),
        (true, true, true),
        (false, false, true),
    ] {
        let mut f = setup();
        f.db.execute(
            "UPDATE mail_connections SET host='imap.gmail.com' WHERE protocol='imap'",
            [],
        )
        .unwrap();
        let first = id(&f, &f.inbox, 1);
        let target = f.work.folder_id.clone();
        let mut row = record(1, false);
        row.provider_identity = Some(if gmail {
            Gmail(900001)
        } else {
            EmailId("900001".into())
        });
        f.service
            .store_message_batch(&f.inbox, &[row.clone()], 3)
            .unwrap();
        row.uid = 50;
        let mut items = vec![row.clone()];
        if duplicates {
            row.uid = 49;
            items.push(row);
        }
        f.service.store_message_batch(&f.work, &items, 50).unwrap();
        let before = id(&f, &f.work, 50);
        schedule(&mut f, std::slice::from_ref(&first), &target);
        let mut rows = claim(&mut f);
        rows[0].target_uid_validity = Some(20);
        rows[0].target_uid_next = Some(51);
        let store = f.service.storage_mut();
        assert!(
            store
                .prepare_move_command(&mut rows, Command::Move)
                .unwrap()
        );
        assert_eq!(
            store
                .save_move_receipts(&mut rows, &[Receipt::Unknown])
                .unwrap(),
            [true]
        );
        assert_eq!(
            store
                .settle_move(
                    &rows[0],
                    Decision::Verify {
                        reason: "no_mapping",
                        pending: true,
                        source_gone: false
                    }
                )
                .unwrap(),
            Outcome::Pending
        );
        let check = checks(&f).pop().unwrap();
        if duplicates {
            assert!(check.ambiguous && check.target_uid.is_none());
            for _ in 0..10 {
                assert_eq!(checks(&f).first(), Some(&check));
            }
        }
        let seen = if absent {
            Observation::GmailTarget(50)
        } else {
            Observation::SourceUsable
        };
        let result = f
            .service
            .storage_mut()
            .finish_move_check(&check, seen)
            .unwrap();
        if gmail && absent && !duplicates {
            assert!(matches!(result, Outcome::Confirmed(_)));
            assert_eq!(id(&f, &f.work, 50), first);
        } else {
            assert_eq!(
                result,
                if absent {
                    Outcome::Unresolved
                } else {
                    Outcome::Returned
                }
            );
            assert_eq!(id(&f, &f.work, 50), before);
        }
    }
}

#[test]
fn late_gmail_target_rearms_one_check_and_never_reissues_the_move() {
    use super::{
        checks::Observation,
        journal::{Command, Receipt},
    };
    let mut f = setup();
    f.db.execute(
        "UPDATE mail_connections SET host='imap.gmail.com' WHERE protocol='imap'",
        [],
    )
    .unwrap();
    let first = id(&f, &f.inbox, 1);
    let target = f.work.folder_id.clone();
    let mut row = record(1, false);
    row.provider_identity = Some(crate::mail::compatibility::ProviderIdentity::Gmail(1234));
    f.service
        .store_message_batch(&f.inbox, &[row.clone()], 3)
        .unwrap();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    let mut rows = claim(&mut f);
    rows[0].target_uid_validity = Some(20);
    rows[0].target_uid_next = Some(51);
    let store = f.service.storage_mut();
    assert!(
        store
            .prepare_move_command(&mut rows, Command::Move)
            .unwrap()
    );
    store
        .save_move_receipts(&mut rows, &[Receipt::Unknown])
        .unwrap();
    store
        .settle_move(
            &rows[0],
            Decision::Verify {
                reason: "no_mapping",
                pending: true,
                source_gone: true,
            },
        )
        .unwrap();
    let check = checks(&f).pop().unwrap();
    f.service
        .storage_mut()
        .finish_move_check(&check, Observation::Inconclusive)
        .unwrap();
    assert!(checks(&f).is_empty());
    row.uid = 50;
    f.service
        .store_message_batch(&f.work, &[row.clone()], 50)
        .unwrap();
    let check = checks(&f).pop().unwrap();
    f.service.store_message_batch(&f.work, &[row], 50).unwrap();
    assert_eq!(checks(&f), std::slice::from_ref(&check));
    assert!(claim(&mut f).is_empty());
    assert!(matches!(
        f.service
            .storage_mut()
            .finish_move_check(&check, Observation::GmailTarget(50))
            .unwrap(),
        Outcome::Confirmed(_)
    ));
}

#[test]
fn landed_contract_keeps_body_search_flags_and_an_independent_attachment_after_clear() {
    let mut f = setup();
    let source = id(&f, &f.inbox, 1);
    let raw = concat!(
        "From: sender@example.test\r\nSubject: Subject 1\r\nMIME-Version: 1.0\r\n",
        "Content-Type: multipart/mixed; boundary=abc\r\n\r\n--abc\r\n",
        "Content-Type: text/plain\r\n\r\nContractReferenceXYZ\r\n--abc\r\n",
        "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=contract.pdf\r\n",
        "Content-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjQKAP+ADQo=\r\n--abc--\r\n"
    ).as_bytes();
    let blob = f.service.body_blobs().put(raw).unwrap();
    let before = f.service.body_identity(&source).unwrap();
    let rendered = crate::mail::render::render_stored(raw, &source, false).unwrap();
    assert!(f.service.body_begin(&before).unwrap());
    assert!(f.service.body_commit(&before, &blob, &rendered).unwrap());
    let work = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&source), &work);
    let row = confirmed_row(&mut f, 51);
    assert!(matches!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Confirmed(_)
    ));
    assert!(!f.service.body_current(&before).unwrap());
    let hits = f
        .service
        .list_emails(&EmailListQuery {
            folder_id: Some(work.clone()),
            text: Some("ContractReferenceXYZ".into()),
            ..Default::default()
        })
        .unwrap()
        .items;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, source);
    f.service
        .set_message_flag(&source, crate::storage::Flag::Flagged, true)
        .unwrap();
    let changes = f
        .service
        .pending_flag_changes(&f.inbox.account_id, 10)
        .unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(
        (changes[0].remote_name.as_str(), changes[0].uid),
        ("Work", 51)
    );
    assert!(f.service.offline_mark_pinned(&source).unwrap());
    assert_eq!(f.service.offline_estimate(&work).unwrap().ready, 1);
    let saved = f
        .service
        .storage_mut()
        .create_local_folder("Saved", None)
        .unwrap();
    let after = f.service.body_identity(&source).unwrap();
    let prepared = f.service.storage().prepare_local_source(after).unwrap();
    let batch = f
        .service
        .storage_mut()
        .commit_local_copies(&saved.id, &[prepared], false, || false)
        .unwrap();
    assert_eq!(batch.ids.len(), 1);
    let export = f.service.export_message_blob(&source).unwrap();
    assert_eq!(f.service.read_export_blob(&export).unwrap(), raw);
    f.service.offline_clear_folder(&work).unwrap();
    assert!(f.service.export_message_blob(&source).is_err());
    let copy = f.service.export_message_blob(&batch.ids[0]).unwrap();
    assert_eq!(f.service.read_export_blob(&copy).unwrap(), raw);
    let parts: u32 =
        f.db.query_row(
            "SELECT count(*) FROM message_parts WHERE message_id=?1 AND filename='contract.pdf'",
            [&batch.ids[0]],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(parts, 1);
}

#[test]
fn reminder_confirmations_and_calendar_batches_ignore_held_mail() {
    use crate::mail::action_items::ActionItemStatus;
    let mut f = setup();
    let held = id(&f, &f.inbox, 1);
    let visible = id(&f, &f.inbox, 2);
    assert!(f.service.watchable_email_account_id(&held).is_ok());
    enter_recovery(&mut f, &held);
    let targets = [
        (visible.clone(), "ai:one".to_owned()),
        (held.clone(), "ai:two".to_owned()),
    ];
    let reminder = f.service.watchable_email_account_id(&held);
    let update = f
        .service
        .set_action_items_status_with_restores(&targets, ActionItemStatus::Dismissed);
    let count: u32 =
        f.db.query_row("SELECT count(*) FROM message_action_states", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(
        (
            reminder.err().map(|e| e.code),
            update.err().map(|e| e.code),
            count
        ),
        (Some(ErrorCode::NotFound), Some(ErrorCode::NotFound), 0)
    );
    assert!(f.service.watchable_email_account_id(&visible).is_ok());
    assert!(
        f.service
            .set_action_items_status_with_restores(&targets[..1], ActionItemStatus::Dismissed)
            .is_ok()
    );
}
#[test]
fn pop3_backup_stops_outside_inbox_and_records_the_restored_position() {
    let mut f = pop3_fixture(Some(
        b"Subject: Saved

content",
    ));
    f.db.execute_batch("INSERT INTO mail_backup_collections VALUES('c','now');
        INSERT INTO mail_backup_sources(id,collection_id,account_id,mailbox_source_id,backend,display_name,address,attached_at)
        SELECT 's','c',id,mailbox_source_id,'pop3',display_name,email_address,'now' FROM accounts WHERE protocol_kind='pop3' OR mail_backend='pop3';
        INSERT INTO mail_backup_policies(source_id,version,epoch,state,changed_at) VALUES('s',1,1,'paused','now');
        INSERT INTO mail_backup_policy_folders SELECT id,'s' FROM folders WHERE role='inbox';
        INSERT INTO mail_backup_runs(id,source_id,binding_version,request_id,request_hash,created_at,state,policy_epoch)
            VALUES('run','s',1,'request','hash','now','registering',1);
        INSERT INTO mail_backup_run_folders(run_id,folder_id,folder_path)
            SELECT 'run',id,remote_name FROM folders WHERE role='inbox';").unwrap();
    while crate::storage::backup::runs::register(&mut f.service.storage_mut().db).unwrap() {}
    let pending = || {
        f.db.query_row(
            "SELECT count(*) FROM mail_backup_items WHERE current_id=?1 AND state='queued'",
            [&f.first],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(pending(), 1);
    for (folder, n) in [(&f.trash, 0), (&f.inbox, 1)] {
        f.service
            .schedule_move(
                std::slice::from_ref(&f.first),
                folder,
                super::MoveMode::All,
                now(),
                Duration::zero(),
            )
            .unwrap();
        assert_eq!(pending(), n);
    }
}
