use std::sync::Arc;

use rusqlite::Connection;
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use crate::{
    accounts::{AccountService, sync_plan::tests::config},
    imap::FolderStatus,
    mail::{ArchiveScope, EmailListQuery, FolderRole, SnoozeScope},
    secrets::test_support::MemorySecrets,
    storage::messages::SyncTarget,
    sync::{folders::FolderRecord, headers::MessageRecord},
};

struct Fixture {
    service: AccountService,
    db: Connection,
    account_id: String,
    inbox: SyncTarget,
    _directory: TempDir,
}

fn folder(name: &str, role: FolderRole, unseen: u32) -> FolderRecord {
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
            unseen,
            uid_next: Some(100),
            uid_validity: Some(10),
            highest_modseq: None,
        }),
    }
}

fn record(uid: u32, is_read: bool, received_at: &str) -> MessageRecord {
    MessageRecord {
        uid,
        message_id_header: Some(format!("snooze-{uid}@example.test")),
        original_message_id: None,
        sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
        in_reply_to: None,
        references_header: None,
        subject: format!("Subject {uid}"),
        from_name: Some("Alice".into()),
        from_address: "alice@example.test".into(),
        to_addresses: vec![],
        cc_addresses: vec![],
        reply_to_addresses: vec![],
        received_at: received_at.into(),
        sent_at: None,
        size: Some(400),
        is_read,
        is_flagged: false,
        flags: vec![],
        has_attachment: false,
        detected_category: crate::mail::MailCategory::Personal,
        is_code_candidate: false,
        list_unsubscribe: None,
    }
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
    let folders = vec![folder("INBOX", FolderRole::Inbox, 2)];
    service
        .store_folders(&account.id, &account.mailbox_source_id, &folders)
        .unwrap();
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let inbox_id: String = db
        .query_row(
            "SELECT id FROM folders WHERE remote_name = 'INBOX'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let inbox = SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id: inbox_id,
        uid_validity: 10,
    };
    service
        .ensure_generation(&inbox, "2026-09-18")
        .unwrap()
        .unwrap();
    service
        .store_message_batch(
            &inbox,
            &[
                record(1, false, "2026-10-10T09:00:00.000Z"),
                record(2, true, "2026-10-15T09:00:00.000Z"),
                record(3, false, "2026-10-20T09:00:00.000Z"),
            ],
            3,
        )
        .unwrap()
        .unwrap();
    db.execute(
        "UPDATE folders SET unread_count = 2, synced_at = '2026-10-31T00:00:00.000Z'",
        [],
    )
    .unwrap();
    Fixture {
        service,
        db,
        account_id: account.id,
        inbox,
        _directory: directory,
    }
}

fn id(f: &Fixture, uid: u32) -> String {
    f.db.query_row(
        "SELECT id FROM messages WHERE folder_id = ?1 AND uid = ?2",
        rusqlite::params![f.inbox.folder_id, uid],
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

#[test]
fn snoozed_mail_leaves_inbox_updates_counts_and_sorts_soonest_first() {
    let mut f = setup();
    let m1 = id(&f, 1); // unread
    let m2 = id(&f, 2); // read
    let m3 = id(&f, 3); // unread

    f.service
        .change_snooze(
            std::slice::from_ref(&m1),
            Some("2099-05-02T09:00:00.000Z"),
            false,
        )
        .unwrap();
    f.service
        .change_snooze(
            std::slice::from_ref(&m2),
            Some("2099-05-01T09:00:00.000Z"),
            false,
        )
        .unwrap();

    // Inbox hides snoozed messages.
    let inbox = f.service.list_emails(&inbox_query()).unwrap();
    assert_eq!(inbox.items.len(), 1);
    assert_eq!(inbox.items[0].id, m3);

    // Folder counts subtract snoozed unread (m1) and expose snoozed_count = 2.
    let folders = f.service.mail_folders(&f.account_id).unwrap();
    let folder = folders
        .iter()
        .find(|fl| fl.role == FolderRole::Inbox)
        .unwrap();
    assert_eq!(folder.unread_count, 1);
    assert_eq!(folder.snoozed_count, Some(2));
    assert_eq!(folder.snoozed_unread_count, Some(1));

    // Snoozed view sorts ascending by snoozed_until (m2 due May 1 before m1 due May 2).
    let snoozed = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            snooze: Some(SnoozeScope::Only),
            ..Default::default()
        })
        .unwrap();
    let snoozed_ids: Vec<&str> = snoozed.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(snoozed_ids, vec![m2.as_str(), m1.as_str()]);
    assert_eq!(
        snoozed.items[0].snoozed_until.as_deref(),
        Some("2099-05-01T09:00:00.000Z")
    );

    // Now overview excludes actively snoozed inbox mail.
    let (counts, latest) = f
        .service
        .overview_new_mail(&Default::default(), "2026-10-01T00:00:00.000Z", 10)
        .unwrap();
    let total: u32 = counts.iter().map(|(_, count)| *count).sum();
    assert_eq!(total, 1);
    assert_eq!(latest.len(), 1);
    assert_eq!(latest[0].id, m3);
}

#[test]
fn snoozing_archived_mail_clears_archive_and_undo_restores_both() {
    let mut f = setup();
    let m1 = id(&f, 1);

    // Archive m1 first.
    f.service
        .change_archive(std::slice::from_ref(&m1), true, false)
        .unwrap();
    let archived = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            archive: Some(ArchiveScope::Only),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(archived.items.len(), 1);

    // Snoozing m1 clears its archive state.
    let snooze_change = f
        .service
        .change_snooze(
            std::slice::from_ref(&m1),
            Some("2099-05-01T09:00:00.000Z"),
            false,
        )
        .unwrap();
    let archived_after = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            archive: Some(ArchiveScope::Only),
            ..Default::default()
        })
        .unwrap();
    assert!(archived_after.items.is_empty());

    // Restoring the snooze receipt puts m1 back into archived and clears snooze.
    f.service.restore_snooze(&snooze_change.entries).unwrap();
    let archived_restored = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            archive: Some(ArchiveScope::Only),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(archived_restored.items.len(), 1);
    assert_eq!(archived_restored.items[0].id, m1);
    assert!(archived_restored.items[0].snoozed_until.is_none());

    // Archiving a snoozed message clears its snooze row, and undoing that archive restores it.
    f.service
        .change_archive(std::slice::from_ref(&m1), false, false)
        .unwrap();
    f.service
        .change_snooze(
            std::slice::from_ref(&m1),
            Some("2099-05-01T09:00:00.000Z"),
            false,
        )
        .unwrap();
    let archive_change = f
        .service
        .change_archive(std::slice::from_ref(&m1), true, false)
        .unwrap();
    let snoozed_after = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            snooze: Some(SnoozeScope::Only),
            ..Default::default()
        })
        .unwrap();
    assert!(snoozed_after.items.is_empty());

    f.service.restore_archive(&archive_change.entries).unwrap();
    let snoozed_restored = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            snooze: Some(SnoozeScope::Only),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(snoozed_restored.items.len(), 1);
    assert_eq!(snoozed_restored.items[0].id, m1);
    assert_eq!(
        snoozed_restored.items[0].snoozed_until.as_deref(),
        Some("2099-05-01T09:00:00.000Z")
    );
}

#[test]
fn waking_due_snooze_surfaces_old_mail_at_top_and_acknowledge_keeps_position() {
    let mut f = setup();
    let m1 = id(&f, 1); // oldest (Oct 10), unread
    let m2 = id(&f, 2); // Oct 15, read
    let m3 = id(&f, 3); // newest (Oct 20), unread

    f.service
        .change_snooze(
            std::slice::from_ref(&m1),
            Some("2099-05-01T09:00:00.000Z"),
            false,
        )
        .unwrap();

    // Wake at a time past snoozed_until (and newer than m3's Oct 20).
    let awakened = f
        .service
        .wake_due_snoozes("2099-05-01T09:00:01.000Z")
        .unwrap();
    assert_eq!(awakened.len(), 1);
    assert_eq!(awakened[0].email_id, m1);

    // Inbox now puts m1 FIRST (above m3), preserves original received_at, and sets snooze_pending.
    let inbox = f.service.list_emails(&inbox_query()).unwrap();
    let ids: Vec<&str> = inbox.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec![m1.as_str(), m3.as_str(), m2.as_str()]);
    assert_eq!(inbox.items[0].received_at, "2026-10-10T09:00:00.000Z");
    assert_eq!(
        inbox.items[0].snooze_awakened_at.as_deref(),
        Some("2099-05-01T09:00:01.000Z")
    );
    assert_eq!(inbox.items[0].snooze_pending, Some(true));
    assert!(inbox.items[0].snoozed_until.is_none());

    // Acknowledging clears snooze_pending while keeping m1 at the top of Inbox!
    f.service
        .acknowledge_snooze_by_ids(std::slice::from_ref(&m1))
        .unwrap();
    let inbox_after = f.service.list_emails(&inbox_query()).unwrap();
    let ids_after: Vec<&str> = inbox_after.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids_after, vec![m1.as_str(), m3.as_str(), m2.as_str()]);
    assert_eq!(inbox_after.items[0].snooze_pending, None);
    assert_eq!(
        inbox_after.items[0].snooze_awakened_at.as_deref(),
        Some("2099-05-01T09:00:01.000Z")
    );
}

#[test]
fn newer_reply_in_same_conversation_auto_wakes_snoozed_sibling() {
    let mut f = setup();
    let m1 = id(&f, 1);

    // Snooze m1 (snoozed_at is now_utc ~ 2026).
    f.service
        .change_snooze(
            std::slice::from_ref(&m1),
            Some("2099-05-01T09:00:00.000Z"),
            false,
        )
        .unwrap();

    // A newer reply arrives referencing m1's Message-ID with received_at > snoozed_at.
    let mut reply = record(4, false, "2099-01-01T09:00:00.000Z");
    reply.in_reply_to = Some("snooze-1@example.test".into());
    reply.subject = "Re: Subject 1".into();
    f.service
        .store_message_batch(&f.inbox, &[reply], 4)
        .unwrap()
        .unwrap();

    // m1's active snooze is automatically cleared so the whole thread is back in Inbox.
    let snoozed = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            snooze: Some(SnoozeScope::Only),
            ..Default::default()
        })
        .unwrap();
    assert!(snoozed.items.is_empty());
}

#[test]
fn sender_grouping_surfaces_awakened_snooze_and_paginates_cleanly() {
    let mut f = setup();
    let m1 = id(&f, 1); // alice, Oct 10 (oldest)
    let mut bob_msg = record(4, false, "2026-10-25T09:00:00.000Z");
    bob_msg.from_name = Some("Bob".into());
    bob_msg.from_address = "bob@example.test".into();
    f.service
        .store_message_batch(&f.inbox, &[bob_msg], 4)
        .unwrap()
        .unwrap();
    let bob_id = id(&f, 4);

    // Aggregate alice's sender rows; normally m3 (Oct 20) represents alice below bob (Oct 25).
    f.service
        .set_contact_aggregation("alice@example.test", true)
        .unwrap();

    // Snooze alice's oldest message m1 and wake it at 2099-05-01.
    f.service
        .change_snooze(
            std::slice::from_ref(&m1),
            Some("2099-05-01T09:00:00.000Z"),
            false,
        )
        .unwrap();
    f.service
        .wake_due_snoozes("2099-05-01T09:00:01.000Z")
        .unwrap();

    // Page 1 (limit 1): alice's group now floats above bob, represented by awakened m1.
    let page1 = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_senders: true,
            limit: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page1.items.len(), 1);
    assert_eq!(page1.items[0].id, m1);
    assert_eq!(page1.items[0].snooze_pending, Some(true));
    assert_eq!(
        page1.items[0].sender_group.as_ref().map(|g| g.total),
        Some(3)
    );
    assert!(page1.next_cursor.is_some());

    // Page 2 via cursor: bob's message follows without skipping or duplicating alice.
    let page2 = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_senders: true,
            limit: Some(1),
            cursor: page1.next_cursor,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page2.items.len(), 1);
    assert_eq!(page2.items[0].id, bob_id);
    assert!(page2.next_cursor.is_none());
}

#[test]
fn finishing_deletion_clears_orphaned_snooze() {
    let mut f = setup();
    let m1 = id(&f, 1);

    f.service
        .change_snooze(
            std::slice::from_ref(&m1),
            Some("2099-05-01T09:00:00.000Z"),
            false,
        )
        .unwrap();
    let before: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_snoozes", [], |r| r.get(0))
            .unwrap();
    assert_eq!(before, 1);

    f.service
        .finish_deletions(std::slice::from_ref(&m1))
        .unwrap();
    let after: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_snoozes", [], |r| r.get(0))
            .unwrap();
    assert_eq!(after, 0);
}
