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
