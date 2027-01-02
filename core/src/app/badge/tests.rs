use rusqlite::Connection;
use tempfile::TempDir;

use super::*;
use crate::MailChangeSource;

fn folder(account: &str, role: FolderRole, unread: u32, known: bool) -> Folder {
    Folder {
        id: uuid::Uuid::new_v4().to_string(),
        account_id: account.into(),
        parent_id: None,
        name: "INBOX".into(),
        role,
        selectable: true,
        counts_known: known,
        unread_count: unread,
        total_count: unread,
        archived_count: 0,
        archived_unread_count: 0,
        snoozed_count: None,
        snoozed_unread_count: None,
        set_aside_count: None,
        set_aside_unread_count: None,
        origin: crate::mail::FolderOrigin::Remote,
        no_inferiors: false,
        system_protected: false,
        virtual_summary: false,
        all_mail: false,
        server_archive_target: false,
        on_demand_sync: false,
        role_overridden: false,
        pinned_position: None,
        pinned_alias: None,
        hidden: false,
        sync_paused: false,
        keep_offline: false,
        sort_order: None,
    }
}

#[test]
fn sums_known_inboxes_of_included_accounts_only() {
    let folders = [
        folder("a", FolderRole::Inbox, 3, true),
        folder("b", FolderRole::Inbox, 4, true),
        // Unknown counts are left out rather than guessed.
        folder("c", FolderRole::Inbox, 9, false),
        folder("a", FolderRole::Junk, 5, true),
        folder("a", FolderRole::Other, 6, true),
        Folder {
            selectable: false,
            ..folder("b", FolderRole::Inbox, 7, true)
        },
    ];
    let mut settings = BadgeSettings::default();
    assert_eq!(count_unread(&folders, &settings), 7);
    settings.excluded_accounts = vec!["b".into(), "gone".into()];
    assert_eq!(count_unread(&folders, &settings), 3);
    settings.enabled = false;
    assert_eq!(count_unread(&folders, &settings), 0);
    let huge = [
        folder("a", FolderRole::Inbox, u32::MAX, true),
        folder("b", FolderRole::Inbox, 1, true),
    ];
    assert_eq!(count_unread(&huge, &BadgeSettings::default()), u32::MAX);
}

#[tokio::test]
async fn follows_the_sidebar_number_through_reading_archiving_and_deleting() {
    let directory = TempDir::new().unwrap();
    let raw = b"Content-Type: text/plain; charset=utf-8\r\n\r\nbody";
    let (core, ids) = MailxCore::body_test_fixture(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[raw, raw, raw, raw],
    )
    .unwrap();
    let on = BadgeSettings::default();
    let account = core.account_identities().unwrap()[0].id.clone();
    // What the sidebar reads for the unified inbox.
    let sidebar = || {
        core.accounts()
            .unwrap()
            .all_folders()
            .unwrap()
            .iter()
            .find(|folder| folder.role == FolderRole::Inbox)
            .unwrap()
            .unread_count
    };
    assert_eq!(core.badge_count(&on).unwrap(), 4);

    core.mail_flags(&ids[..1], Some(true), None, MailChangeSource::User)
        .unwrap();
    assert_eq!(core.badge_count(&on).unwrap(), 3);

    core.mail_archive(&ids[1..2]).unwrap();
    assert_eq!(core.badge_count(&on).unwrap(), 2);

    let deletion = core.delete_emails(&ids[2..3], true).unwrap();
    assert_eq!(core.badge_count(&on).unwrap(), 1);
    assert_eq!(core.badge_count(&on).unwrap(), sidebar());
    core.undo_delete(&deletion.batch_id).unwrap();
    assert_eq!(core.badge_count(&on).unwrap(), 2);
    assert_eq!(core.badge_count(&on).unwrap(), sidebar());

    let excluded = BadgeSettings {
        excluded_accounts: vec![account.clone()],
        ..BadgeSettings::default()
    };
    assert_eq!(core.badge_count(&excluded).unwrap(), 0);
    let off = BadgeSettings {
        enabled: false,
        ..BadgeSettings::default()
    };
    assert_eq!(core.badge_count(&off).unwrap(), 0);

    // An inbox whose counts were never confirmed by the server is skipped.
    Connection::open(directory.path().join("mailx.sqlite3"))
        .unwrap()
        .execute("UPDATE folders SET synced_at = ''", [])
        .unwrap();
    assert_eq!(core.badge_count(&on).unwrap(), 0);
}

#[tokio::test]
async fn unread_counts_main_list_only_excludes_folded_categories_from_folders_and_badge() {
    let directory = TempDir::new().unwrap();
    let raw = b"Content-Type: text/plain; charset=utf-8\r\n\r\nbody";
    let (core, ids) = MailxCore::body_test_fixture(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[raw, raw, raw],
    )
    .unwrap();
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.execute(
        "UPDATE messages SET detected_category = 'notifications' WHERE id = ?1",
        [&ids[1]],
    )
    .unwrap();
    db.execute(
        "UPDATE messages SET detected_category = 'newsletters' WHERE id = ?1",
        [&ids[2]],
    )
    .unwrap();

    let on = BadgeSettings::default();
    let inbox_unread = || {
        core.accounts()
            .unwrap()
            .all_folders_with_options(core.unread_counts_main_list_only())
            .unwrap()
            .into_iter()
            .find(|f| f.role == FolderRole::Inbox)
            .unwrap()
            .unread_count
    };

    // Default: all unread inbox messages count (3).
    assert_eq!(inbox_unread(), 3);
    assert_eq!(core.badge_count(&on).unwrap(), 3);

    // Main-list-only mode excludes the 2 folded messages -> 1.
    core.set_unread_counts_main_list_only(true);
    assert_eq!(inbox_unread(), 1);
    assert_eq!(core.badge_count(&on).unwrap(), 1);

    // Turning it back off restores 3.
    core.set_unread_counts_main_list_only(false);
    assert_eq!(inbox_unread(), 3);
    assert_eq!(core.badge_count(&on).unwrap(), 3);
}

#[tokio::test]
async fn badge_query_skips_excluded_accounts_and_empty_or_non_inbox_folders() {
    let directory = TempDir::new().unwrap();
    let (core, _) = MailxCore::body_test_fixture(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[b"Content-Type: text/plain\r\n\r\nbody"],
    )
    .unwrap();
    let account = core.account_identities().unwrap()[0].id.clone();
    let candidates = |excluded: &[String]| {
        core.accounts()
            .unwrap()
            .badge_inboxes(false, excluded)
            .unwrap()
    };
    assert_eq!(candidates(&[]).len(), 1);
    assert!(candidates(&[account]).is_empty());
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.execute("UPDATE folders SET unread_count = 0", [])
        .unwrap();
    assert!(candidates(&[]).is_empty());
    db.execute("UPDATE folders SET unread_count = 1, role = 'other'", [])
        .unwrap();
    assert!(candidates(&[]).is_empty());
}

#[tokio::test]
async fn unread_inbox_email_ids_tracks_read_archive_delete_move_and_blocked() {
    let directory = TempDir::new().unwrap();
    let raw_a = b"From: alice@example.com\r\nSubject: A\r\nContent-Type: text/plain\r\n\r\nbody";
    let raw_b = b"From: bob@example.com\r\nSubject: B\r\nContent-Type: text/plain\r\n\r\nbody";
    let raw_c = b"From: carol@example.com\r\nSubject: C\r\nContent-Type: text/plain\r\n\r\nbody";
    let raw_d = b"From: dave@example.com\r\nSubject: D\r\nContent-Type: text/plain\r\n\r\nbody";
    let raw_e = b"From: eve@example.com\r\nSubject: E\r\nContent-Type: text/plain\r\n\r\nbody";
    let (core, ids) = MailxCore::body_test_fixture(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[raw_a, raw_b, raw_c, raw_d, raw_e],
    )
    .unwrap();

    assert!(core.unread_inbox_email_ids(&[]).unwrap().is_empty());
    let all = core.unread_inbox_email_ids(&ids).unwrap();
    assert_eq!(all.len(), 5);

    // Mark first as read -> dropped.
    core.mail_flags(&ids[0..1], Some(true), None, MailChangeSource::User)
        .unwrap();
    assert!(!core.unread_inbox_email_ids(&ids).unwrap().contains(&ids[0]));

    // Archive second -> dropped.
    core.mail_archive(&ids[1..2]).unwrap();
    assert!(!core.unread_inbox_email_ids(&ids).unwrap().contains(&ids[1]));

    // Pending soft-delete third -> dropped during undo window, returns if undone.
    let deletion = core.delete_emails(&ids[2..3], true).unwrap();
    assert!(!core.unread_inbox_email_ids(&ids).unwrap().contains(&ids[2]));
    core.undo_delete(&deletion.batch_id).unwrap();
    assert!(core.unread_inbox_email_ids(&ids).unwrap().contains(&ids[2]));

    // Pending move out of Inbox -> dropped.
    let account_id = core.account_identities().unwrap()[0].id.clone();
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    let source_id: String = db
        .query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [&account_id],
            |row| row.get(0),
        )
        .unwrap();
    db.execute(
        "INSERT INTO folders (id, account_id, mailbox_source_id, parent_id, name, remote_name, role, selectable, unread_count, total_count, synced_at, origin, attributes)
         VALUES ('other-folder', ?1, ?2, NULL, 'Projects', 'Projects', 'other', 1, 0, 0, '2026-01-01T00:00:00Z', 'remote', '[]')",
        rusqlite::params![account_id, source_id],
    )
    .unwrap();
    core.move_emails(&ids[3..4], "other-folder", false).unwrap();
    assert!(!core.unread_inbox_email_ids(&ids).unwrap().contains(&ids[3]));

    // Blocked sender -> dropped.
    db.execute(
        "UPDATE messages SET from_address = 'eve@example.com' WHERE id = ?1",
        [&ids[4]],
    )
    .unwrap();
    core.set_sender_rule(
        "eve@example.com",
        crate::SenderRuleState {
            is_blocked: true,
            ..Default::default()
        },
    )
    .unwrap();
    let remaining = core.unread_inbox_email_ids(&ids).unwrap();
    assert_eq!(remaining.len(), 1);
    assert!(remaining.contains(&ids[2]));
}
