use std::sync::Arc;

use rusqlite::Connection;
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use crate::{
    accounts::{AccountService, sync_plan::tests::config},
    imap::FolderStatus,
    mail::{ArchiveScope, EmailListQuery, FolderRole, MarkReadScope, SetAsideScope, SnoozeScope},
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
        message_id_header: Some(format!("set-aside-{uid}@example.test")),
        original_message_id: None,
        provider_identity: None,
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
        detected_category: crate::mail::MailCategory::personal(),
        is_code_candidate: false,
        list_unsubscribe: None,
        list_unsubscribe_post: None,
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
            "SELECT id FROM folders WHERE account_id = ?1 AND role = 'inbox'",
            [&account.id],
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
        .ensure_generation(&inbox, "2026-12-01")
        .unwrap()
        .unwrap();
    service
        .store_message_batch(
            &inbox,
            &[
                record(1, false, "2026-12-01T10:00:00.000Z"),
                record(2, true, "2026-12-02T10:00:00.000Z"),
                record(3, false, "2026-12-03T10:00:00.000Z"),
            ],
            3,
        )
        .unwrap()
        .unwrap();
    db.execute(
        "UPDATE folders SET unread_count = 2, synced_at = '2026-12-03T10:01:00.000Z'",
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

fn id_of(db: &Connection, uid: u32) -> String {
    db.query_row("SELECT id FROM messages WHERE uid = ?1", [uid], |row| {
        row.get(0)
    })
    .unwrap()
}

#[test]
fn set_aside_hides_from_inbox_subtracts_unread_and_restores_on_undo() {
    let mut f = setup();
    let m1 = id_of(&f.db, 1); // unread
    let m2 = id_of(&f.db, 2); // read

    let changed = f
        .service
        .storage_mut()
        .change_set_aside(
            &[m1.clone(), m2.clone()],
            true,
            false,
            "2026-12-04T08:00:00.000Z",
        )
        .unwrap();
    assert_eq!(changed.processed_count, 2);
    assert_eq!(changed.entries.len(), 2);

    // Inbox excludes set-aside messages by default.
    let inbox_page = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(inbox_page.items.len(), 1);
    assert_eq!(inbox_page.items[0].id, id_of(&f.db, 3));

    // Set Aside view returns both messages with set_aside = true.
    let set_aside_page = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            set_aside: Some(SetAsideScope::Only),
            ..Default::default()
        })
        .unwrap();
    let ids: Vec<&str> = set_aside_page.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec![m2.as_str(), m1.as_str()]);
    assert!(set_aside_page.items.iter().all(|i| i.set_aside));

    // Folder counts subtract set-aside unread (m1) and expose total=2, unread=1.
    let folders = f.service.all_folders().unwrap();
    let inbox_folder = folders
        .iter()
        .find(|fl| fl.account_id == f.account_id && fl.role == FolderRole::Inbox)
        .unwrap();
    assert_eq!(inbox_folder.set_aside_count, Some(2));
    assert_eq!(inbox_folder.set_aside_unread_count, Some(1));
    assert_eq!(inbox_folder.unread_count, 1);

    // MarkReadScope::UnifiedRole(Inbox) does not mark set-aside m1 read.
    let (marked_inbox, _, _) = f
        .service
        .mark_scope_read(
            &MarkReadScope::UnifiedRole {
                role: FolderRole::Inbox,
            },
            None,
        )
        .unwrap();
    assert_eq!(marked_inbox, 1);
    let m1_detail = f.service.get_email(&m1).unwrap();
    assert!(!m1_detail.summary.is_read);
    assert!(m1_detail.summary.set_aside);

    // MarkReadScope::SetAside marks m1 read.
    let (marked_sa, _, _) = f
        .service
        .mark_scope_read(&MarkReadScope::SetAside { account_id: None }, None)
        .unwrap();
    assert_eq!(marked_sa, 1);
    assert!(f.service.get_email(&m1).unwrap().summary.is_read);

    // Undo restores both back to Inbox.
    f.service
        .storage_mut()
        .restore_set_aside(&changed.entries)
        .unwrap();
    let inbox_after = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(inbox_after.items.len(), 3);
    assert!(inbox_after.items.iter().all(|i| !i.set_aside));
}

#[test]
fn mutual_exclusion_with_archive_and_snooze_preserves_symmetric_undo() {
    let mut f = setup();
    let m1 = id_of(&f.db, 1);

    // Set aside -> Archive clears set_aside; Undo Archive restores set_aside!
    f.service
        .storage_mut()
        .change_set_aside(
            std::slice::from_ref(&m1),
            true,
            false,
            "2026-12-04T08:00:00.000Z",
        )
        .unwrap();
    let arch = f
        .service
        .storage_mut()
        .change_archive_with(std::slice::from_ref(&m1), true, false, false)
        .unwrap();
    let detail = f.service.get_email(&m1).unwrap();
    assert!(detail.summary.archived);
    assert!(!detail.summary.set_aside);

    f.service
        .storage_mut()
        .restore_archive(&arch.entries)
        .unwrap();
    let detail = f.service.get_email(&m1).unwrap();
    assert!(!detail.summary.archived);
    assert!(detail.summary.set_aside);

    // Set aside -> Snooze clears set_aside; Undo Snooze restores set_aside!
    let snz = f
        .service
        .storage_mut()
        .change_snooze(
            std::slice::from_ref(&m1),
            Some("2026-12-10T09:00:00.000Z"),
            false,
            "2026-12-04T09:00:00.000Z",
        )
        .unwrap();
    let detail = f.service.get_email(&m1).unwrap();
    assert!(detail.summary.snoozed_until.is_some());
    assert!(!detail.summary.set_aside);

    f.service
        .storage_mut()
        .restore_snooze(&snz.entries)
        .unwrap();
    let detail = f.service.get_email(&m1).unwrap();
    assert!(detail.summary.snoozed_until.is_none());
    assert!(detail.summary.set_aside);

    // Archive -> Set aside clears archive; Undo Set aside restores archive!
    f.service
        .storage_mut()
        .change_archive_with(std::slice::from_ref(&m1), true, false, false)
        .unwrap();
    let sa = f
        .service
        .storage_mut()
        .change_set_aside(
            std::slice::from_ref(&m1),
            true,
            false,
            "2026-12-04T10:00:00.000Z",
        )
        .unwrap();
    let detail = f.service.get_email(&m1).unwrap();
    assert!(detail.summary.set_aside);
    assert!(!detail.summary.archived);

    f.service
        .storage_mut()
        .restore_set_aside(&sa.entries)
        .unwrap();
    let detail = f.service.get_email(&m1).unwrap();
    assert!(!detail.summary.set_aside);
    assert!(detail.summary.archived);

    // Snooze -> Set aside clears snooze; Undo Set aside restores snooze!
    f.service
        .storage_mut()
        .change_snooze(
            std::slice::from_ref(&m1),
            Some("2026-12-10T09:00:00.000Z"),
            false,
            "2026-12-04T11:00:00.000Z",
        )
        .unwrap();
    let sa2 = f
        .service
        .storage_mut()
        .change_set_aside(
            std::slice::from_ref(&m1),
            true,
            false,
            "2026-12-04T12:00:00.000Z",
        )
        .unwrap();
    let detail = f.service.get_email(&m1).unwrap();
    assert!(detail.summary.set_aside);
    assert!(detail.summary.snoozed_until.is_none());

    f.service
        .storage_mut()
        .restore_set_aside(&sa2.entries)
        .unwrap();
    let detail = f.service.get_email(&m1).unwrap();
    assert!(!detail.summary.set_aside);
    assert_eq!(
        detail.summary.snoozed_until.as_deref(),
        Some("2026-12-10T09:00:00.000Z")
    );

    // Also verify ArchiveScope::Only and SnoozeScope::Only do not return set-aside items.
    f.service
        .storage_mut()
        .change_set_aside(
            std::slice::from_ref(&m1),
            true,
            false,
            "2026-12-04T13:00:00.000Z",
        )
        .unwrap();
    assert!(
        f.service
            .list_emails(&EmailListQuery {
                folder_role: Some(FolderRole::Inbox),
                archive: Some(ArchiveScope::Only),
                ..Default::default()
            })
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        f.service
            .list_emails(&EmailListQuery {
                folder_role: Some(FolderRole::Inbox),
                snooze: Some(SnoozeScope::Only),
                ..Default::default()
            })
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn set_aside_never_inherits_by_header_after_a_reset() {
    let mut f = setup();
    let m1 = id_of(&f.db, 1);
    f.service
        .storage_mut()
        .change_set_aside(&[m1], true, false, "2026-12-04T08:00:00.000Z")
        .unwrap();

    // Simulate UIDVALIDITY reset with new UID 55 carrying the same Message-ID.
    let mut rebuilt = record(55, false, "2026-12-01T10:00:00.000Z");
    rebuilt.message_id_header = Some("set-aside-1@example.test".into());
    let next_target = SyncTarget {
        uid_validity: 20,
        ..f.inbox.clone()
    };
    f.service
        .ensure_generation(&next_target, "2026-12-05")
        .unwrap()
        .unwrap();
    f.service
        .store_message_batch(&next_target, &[rebuilt], 55)
        .unwrap()
        .unwrap();

    let set_aside_page = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            set_aside: Some(SetAsideScope::Only),
            ..Default::default()
        })
        .unwrap();
    assert!(set_aside_page.items.is_empty());
}
