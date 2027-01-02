//! Phase 3 acceptance coverage for the on-demand local container.

use tempfile::TempDir;
use uuid::Uuid;

use super::Storage;
use crate::accounts::types::{AccountAuthenticationSummary, MailConnection};
use crate::error::ErrorCode;
use crate::mail::render::render;
use crate::mail::{FolderOrigin, FolderRole};
use crate::storage::import_export::LocalImportOutcome;
use crate::sync::headers::parse_file_header;

#[test]
fn local_container_is_created_on_demand_without_credentials_or_server_rows() {
    let directory = TempDir::new().unwrap();
    let mut storage = Storage::open(directory.path()).unwrap();

    let id = storage.ensure_local_account().unwrap();
    let again = storage.ensure_local_account().unwrap();
    assert_eq!(id, again);

    let (protocol_kind, legacy, source, email, display): (String, String, String, String, String) = storage
        .db
        .query_row(
            "SELECT COALESCE(protocol_kind, ''), mail_backend, mailbox_source_id, email_address, display_name
             FROM accounts WHERE id = ?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .unwrap();
    assert_eq!(protocol_kind, "local");
    assert_eq!(legacy, "imapSmtp");
    assert_eq!(source, "local");
    assert_eq!(email, "");
    assert_eq!(display, "Local Folders");

    for table in [
        "auth_profiles",
        "mail_connections",
        "ews_connections",
        "pop3_connections",
        "graph_connections",
        "network_routes",
    ] {
        let count: i64 = storage
            .db
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE account_id = ?1"),
                [&id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "{table} must stay empty for the local container");
    }

    let (origin, role, name, selectable, uid_validity): (String, String, String, bool, u32) = storage
        .db
        .query_row(
            "SELECT origin, role, name, selectable, uid_validity FROM folders WHERE account_id = ?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        (
            origin.as_str(),
            role.as_str(),
            name.as_str(),
            selectable,
            uid_validity
        ),
        ("local", "trash", "Trash", true, 1)
    );

    let (generation, highest): (u32, u32) = storage
        .db
        .query_row(
            "SELECT generation, highest_uid FROM folder_seq
             WHERE folder_id IN (SELECT id FROM folders WHERE account_id = ?1)",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((generation, highest), (1, 0));

    let local_count: i64 = storage
        .db
        .query_row(
            "SELECT COUNT(*) FROM accounts WHERE protocol_kind = 'local'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(local_count, 1);
    let trash_count: i64 = storage
        .db
        .query_row(
            "SELECT COUNT(*) FROM folders WHERE account_id = ?1 AND role = 'trash'",
            [&id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(trash_count, 1);

    let snapshot = storage.load(&id).unwrap();
    assert!(matches!(
        snapshot.account.connection,
        MailConnection::Local { .. }
    ));
    assert!(matches!(
        snapshot.account.authentication,
        AccountAuthenticationSummary::Local
    ));
    assert!(snapshot.profiles.is_empty());
    assert!(snapshot.proxy_secret.is_none());
}

fn insert_local_message(
    storage: &Storage,
    account_id: &str,
    folder_id: &str,
    uid: u32,
    unread: bool,
    subject: &str,
) -> String {
    let id = Uuid::new_v4().to_string();
    storage
        .db
        .execute(
            "INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                 subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                 is_read, is_flagged, flags, has_attachment, remote_state, updated_at,
                 sync_link_state, body_retention, body_state)
             VALUES (?1, ?2, 'local', ?3, 1, ?4, ?5, 'sender@example.test', '[]', '[]', '[]',
                 '2026-11-01T10:00:00.000Z', ?6, 0, '[]', 0, 'present',
                 '2026-11-01T10:00:00.000Z', 'local_only', 'authoritative', 'ready')",
            rusqlite::params![id, account_id, folder_id, uid, subject, !unread as i64],
        )
        .unwrap();
    id
}

#[test]
fn local_folders_are_created_nested_and_names_stay_unique() {
    let directory = TempDir::new().unwrap();
    let mut storage = Storage::open(directory.path()).unwrap();

    let top = storage.create_local_folder("  Archive  ", None).unwrap();
    assert_eq!(top.name, "Archive");
    assert_eq!(top.origin, FolderOrigin::Local);
    assert_eq!(top.role, FolderRole::Other);
    assert!(top.selectable);
    assert!(top.counts_known);
    assert_eq!((top.unread_count, top.total_count), (0, 0));

    let nested = storage.create_local_folder("2026", Some(&top.id)).unwrap();
    assert_eq!(nested.parent_id.as_deref(), Some(top.id.as_str()));

    // Sibling names ignore case; the same name may exist under another parent.
    let clash = storage.create_local_folder("archive", None).unwrap_err();
    assert_eq!(clash.code, ErrorCode::Validation);
    let other = storage.create_local_folder("Other", None).unwrap();
    storage
        .create_local_folder("ARCHIVE", Some(&other.id))
        .unwrap();

    assert_eq!(
        storage.create_local_folder("   ", None).unwrap_err().code,
        ErrorCode::Validation
    );
    assert_eq!(
        storage
            .create_local_folder("bad\u{7}name", None)
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
    assert_eq!(
        storage
            .create_local_folder(&"x".repeat(256), None)
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
    assert_eq!(
        storage
            .create_local_folder("orphan", Some(&Uuid::new_v4().to_string()))
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );

    let trash: String = storage
        .db
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = 'trash'",
            [&top.account_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        storage
            .create_local_folder("under-trash", Some(&trash))
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );

    // The list carries the origin so the host can group local folders apart.
    let folders = storage.mail_folders(&top.account_id).unwrap();
    let listed = folders
        .iter()
        .find(|folder| folder.id == nested.id)
        .unwrap();
    assert_eq!(listed.origin, FolderOrigin::Local);
    assert!(listed.counts_known);
}

#[test]
fn local_folders_rename_but_structural_trash_does_not() {
    let directory = TempDir::new().unwrap();
    let mut storage = Storage::open(directory.path()).unwrap();

    let first = storage.create_local_folder("First", None).unwrap();
    storage.create_local_folder("Second", None).unwrap();
    let renamed = storage
        .rename_local_folder(&first.id, "  Projects ")
        .unwrap();
    assert_eq!(renamed.name, "Projects");
    assert_eq!(
        storage
            .rename_local_folder(&first.id, "second")
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
    // Keeping the folder's own name (even with different case) is not a clash.
    storage.rename_local_folder(&first.id, "PROJECTS").unwrap();

    let trash: String = storage
        .db
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = 'trash'",
            [&first.account_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        storage.rename_local_folder(&trash, "Bin").unwrap_err().code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        storage
            .rename_local_folder(&Uuid::new_v4().to_string(), "Gone")
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

#[test]
fn deleting_a_local_folder_moves_its_subtree_mail_into_trash() {
    let directory = TempDir::new().unwrap();
    let mut storage = Storage::open(directory.path()).unwrap();

    let parent = storage.create_local_folder("Parent", None).unwrap();
    let child = storage
        .create_local_folder("Child", Some(&parent.id))
        .unwrap();
    let keep = storage.create_local_folder("Keep", None).unwrap();
    let parent_message = insert_local_message(
        &storage,
        &parent.account_id,
        &parent.id,
        1,
        true,
        "parent mail",
    );
    let child_message = insert_local_message(
        &storage,
        &child.account_id,
        &child.id,
        1,
        false,
        "child mail",
    );
    let kept_message =
        insert_local_message(&storage, &keep.account_id, &keep.id, 1, true, "kept mail");

    let trash: String = storage
        .db
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = 'trash'",
            [&parent.account_id],
            |row| row.get(0),
        )
        .unwrap();

    let deleted = storage.delete_local_folder(&parent.id).unwrap();
    assert_eq!(deleted.moved_messages, 2);
    assert_eq!(deleted.trash_folder_id, trash);
    assert_eq!(deleted.folder_id, parent.id);

    let (id, folder_id, uid, uid_validity, link): (String, String, u32, u32, String) = storage
        .db
        .query_row(
            "SELECT id, folder_id, uid, uid_validity, sync_link_state FROM messages
             WHERE id = ?1",
            [&parent_message],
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
        .unwrap();
    assert_eq!(id, parent_message, "the message keeps its local id");
    assert_eq!(folder_id, trash);
    assert_eq!(uid_validity, 1);
    assert_eq!(link, "local_only");

    let child_uid: u32 = storage
        .db
        .query_row(
            "SELECT uid FROM messages WHERE id = ?1",
            [&child_message],
            |row| row.get(0),
        )
        .unwrap();
    assert_ne!(child_uid, uid, "each moved message gets a fresh Trash uid");
    let kept_folder: String = storage
        .db
        .query_row(
            "SELECT folder_id FROM messages WHERE id = ?1",
            [&kept_message],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept_folder, keep.id, "other folders are untouched");

    let (unread, total): (u32, u32) = storage
        .db
        .query_row(
            "SELECT unread_count, total_count FROM folders WHERE id = ?1",
            [&trash],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((unread, total), (1, 2));
    let highest: u32 = storage
        .db
        .query_row(
            "SELECT highest_uid FROM folder_seq WHERE folder_id = ?1",
            [&trash],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(highest, 2);

    for gone in [&parent.id, &child.id] {
        let count: u32 = storage
            .db
            .query_row(
                "SELECT COUNT(*) FROM folders WHERE id = ?1",
                [gone],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }
    assert_eq!(
        storage.delete_local_folder(&trash).unwrap_err().code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        storage
            .delete_local_folder(&Uuid::new_v4().to_string())
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

#[test]
fn saving_to_a_local_folder_copies_the_whole_message_without_touching_the_original() {
    let directory = TempDir::new().unwrap();
    let mut storage = Storage::open(directory.path()).unwrap();
    let target = storage.create_local_folder("Saved", None).unwrap();

    storage
        .db
        .execute_batch(
            "INSERT INTO accounts (id, revision, display_name, email_address, mailbox_source_id,
                 mail_backend, protocol_kind, created_at, updated_at)
             VALUES ('acc-net', 1, 'Work', 'work@example.test', 'src-a', 'imapSmtp', 'imapSmtp',
                 '2026-11-01T00:00:00.000Z', '2026-11-01T00:00:00.000Z');
             INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, name, role,
                 selectable, attributes, unread_count, total_count, synced_at, origin)
             VALUES ('fld-inbox', 'acc-net', 'src-a', 'INBOX', 'Inbox', 'inbox', 1, '[]', 1, 1,
                 '2026-11-01T00:00:00.000Z', 'remote');
             INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                 subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                 is_read, is_flagged, flags, has_attachment, remote_state, updated_at,
                 sync_link_state, body_retention, body_state)
             VALUES ('msg-src', 'acc-net', 'src-a', 'fld-inbox', 1, 7, 'Quarterly report',
                 'boss@example.test', '[]', '[]', '[]', '2026-11-01T09:00:00.000Z', 0, 0, '[]', 1,
                 'present', '2026-11-01T09:00:00.000Z', 'linked', 'cache', 'ready');
             INSERT INTO message_bodies (message_id, raw_sha256, raw_size, plain_text, sanitized_html,
                 sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
             VALUES ('msg-src', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 2048,
                 'Quarterly report', '<p>Quarterly report</p>', 1, '[]', 0, 0,
                 '2026-11-01T09:05:00.000Z');
             INSERT INTO message_parts (message_id, part_index, content_id, filename, mime_type, size, is_inline)
             VALUES ('msg-src', 0, NULL, 'report.pdf', 'application/pdf', 2048, 0);",
        )
        .unwrap();

    let original = storage
        .blobs
        .put(b"Subject: Quarterly report\r\n\r\nQuarterly report")
        .unwrap();
    storage
        .db
        .execute(
            "UPDATE message_bodies SET raw_sha256=?1,raw_size=?2 WHERE message_id='msg-src'",
            rusqlite::params![original.sha256, i64::try_from(original.size).unwrap()],
        )
        .unwrap();
    let copied = storage
        .copy_messages_to_local(&["msg-src".to_owned()], &target.id)
        .unwrap();
    assert_eq!(copied.len(), 1);
    let (account_id, source, folder, uid, uid_validity, link, retention, body_state): (
        String,
        String,
        String,
        u32,
        u32,
        String,
        String,
        String,
    ) = storage
        .db
        .query_row(
            "SELECT account_id, mailbox_source_id, folder_id, uid, uid_validity,
                    sync_link_state, body_retention, body_state
             FROM messages WHERE id = ?1",
            [&copied[0]],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(account_id, target.account_id);
    assert_eq!(source, "local");
    assert_eq!(folder, target.id);
    assert_eq!((uid, uid_validity), (1, 1));
    assert_eq!(link, "local_only");
    assert_eq!(retention, "authoritative");
    assert_eq!(body_state, "ready");

    let raw_sha256: String = storage
        .db
        .query_row(
            "SELECT raw_sha256 FROM message_bodies WHERE message_id = ?1",
            [&copied[0]],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(raw_sha256, original.sha256);
    let parts: u32 = storage
        .db
        .query_row(
            "SELECT COUNT(*) FROM message_parts WHERE message_id = ?1",
            [&copied[0]],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(parts, 1);
    let indexed: bool = storage
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM search_docs WHERE email_id = ?1)",
            [&copied[0]],
            |row| row.get(0),
        )
        .unwrap();
    assert!(indexed, "the copy is searchable right away");

    let original_folder: String = storage
        .db
        .query_row(
            "SELECT folder_id FROM messages WHERE id = 'msg-src'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(original_folder, "fld-inbox", "the original stays put");
    let (unread, total): (u32, u32) = storage
        .db
        .query_row(
            "SELECT unread_count, total_count FROM folders WHERE id = ?1",
            [&target.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((unread, total), (1, 1));

    // A second save mints a new uid and counts the copy again.
    let again = storage
        .copy_messages_to_local(&["msg-src".to_owned()], &target.id)
        .unwrap();
    let second_uid: u32 = storage
        .db
        .query_row(
            "SELECT uid FROM messages WHERE id = ?1",
            [&again[0]],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(second_uid, 2);

    // Nothing is printed from an unfetched body, and local mail moves rather
    // than copying inside its own container.
    storage
        .db
        .execute(
            "UPDATE messages SET body_state = 'missing' WHERE id = 'msg-src'",
            [],
        )
        .unwrap();
    assert_eq!(
        storage
            .copy_messages_to_local(&["msg-src".to_owned()], &target.id)
            .unwrap_err()
            .code,
        ErrorCode::BodyNotCached
    );
    storage
        .db
        .execute(
            "UPDATE messages SET body_state = 'ready' WHERE id = 'msg-src'",
            [],
        )
        .unwrap();
    storage
        .db
        .execute(
            "UPDATE message_bodies SET is_partial = 1 WHERE message_id = 'msg-src'",
            [],
        )
        .unwrap();
    assert_eq!(
        storage
            .copy_messages_to_local(&["msg-src".to_owned()], &target.id)
            .unwrap_err()
            .code,
        ErrorCode::BodyNotCached
    );
    storage
        .db
        .execute(
            "UPDATE message_bodies SET is_partial = 0 WHERE message_id = 'msg-src'",
            [],
        )
        .unwrap();
    assert_eq!(
        storage
            .copy_messages_to_local(&[copied[0].clone()], &target.id)
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
}

#[test]
fn importing_an_eml_stores_the_whole_mime_and_undo_removes_it() {
    let directory = TempDir::new().unwrap();
    let mut storage = Storage::open(directory.path()).unwrap();
    let folder = storage.create_local_folder("Imported", None).unwrap();
    let raw = b"From: Alice <alice@example.test>\r\nTo: bob@example.test\r\nSubject: Hello\r\nDate: Wed, 01 Oct 2025 10:00:00 +0000\r\nMessage-ID: <x@example.test>\r\nContent-Type: multipart/mixed; boundary=\"BB\"\r\n\r\n--BB\r\nContent-Type: text/plain\r\n\r\nbody\r\n--BB\r\nContent-Type: application/pdf; name=\"a.pdf\"\r\nContent-Disposition: attachment; filename=\"a.pdf\"\r\n\r\nPDF\r\n--BB--\r\n";
    let (batch, _account_id, _source_id) = storage.start_local_import(&folder.id).unwrap();
    let message_id = Uuid::new_v4().to_string();
    let rendered = render(raw, &message_id).unwrap();
    let record = parse_file_header(raw, chrono::Utc::now());
    let blob = storage.put_blob(raw).unwrap();
    assert_eq!(
        storage
            .import_local_message(&batch, &folder.id, &blob, &message_id, &record, &rendered)
            .unwrap(),
        LocalImportOutcome::Imported
    );
    storage.finish_local_import(&batch, 1, 1, 0, 0).unwrap();

    let (subject, from, link, retention, batch_id, body_state): (
        String,
        String,
        String,
        String,
        String,
        String,
    ) = storage
        .db
        .query_row(
            "SELECT subject, from_address, sync_link_state, body_retention,
                    import_batch_id, body_state
             FROM messages WHERE id = ?1",
            [&message_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(subject, "Hello");
    assert_eq!(from, "alice@example.test");
    assert_eq!(link, "local_only");
    assert_eq!(retention, "authoritative");
    assert_eq!(batch_id, batch);
    assert_eq!(body_state, "ready");

    let parts: u32 = storage
        .db
        .query_row(
            "SELECT COUNT(*) FROM message_parts WHERE message_id = ?1",
            [&message_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(parts, 1, "the attachment is part of the stored message");
    let indexed: bool = storage
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM search_docs WHERE email_id = ?1)",
            [&message_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(indexed);

    let exported = storage.export_message_blob(&message_id).unwrap();
    assert_eq!(exported.sha256, blob.sha256);
    assert_eq!(storage.read_blob(&exported).unwrap(), raw);
    let rows = storage.export_local_folder_rows(&folder.id).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].blob.sha256, blob.sha256);

    // Importing the same bytes again is a duplicate, never a second row.
    let second_id = Uuid::new_v4().to_string();
    let second = render(raw, &second_id).unwrap();
    assert_eq!(
        storage
            .import_local_message(
                &batch,
                &folder.id,
                &blob,
                &second_id,
                &parse_file_header(raw, chrono::Utc::now()),
                &second,
            )
            .unwrap(),
        LocalImportOutcome::Duplicate
    );
    let total: u32 = storage
        .db
        .query_row(
            "SELECT total_count FROM folders WHERE id = ?1",
            [&folder.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(total, 1);

    assert_eq!(storage.undo_import_batch(&batch).unwrap(), 1);
    let remaining: u32 = storage
        .db
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE folder_id = ?1",
            [&folder.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0);
    let retired: bool = storage
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM blob_retirements WHERE raw_sha256 = ?1)",
            [&blob.sha256],
            |row| row.get(0),
        )
        .unwrap();
    assert!(retired, "the blob is retired when nothing else uses it");
    assert_eq!(
        storage.undo_import_batch(&batch).unwrap_err().code,
        ErrorCode::Validation,
        "a batch cannot be undone twice"
    );
}

#[test]
fn deleting_a_local_folder_takes_back_pending_work_instead_of_losing_mail() {
    let directory = TempDir::new().unwrap();
    let mut storage = Storage::open(directory.path()).unwrap();

    let doomed = storage.create_local_folder("Doomed", None).unwrap();
    let elsewhere = storage.create_local_folder("Elsewhere", None).unwrap();
    let pending_delete = insert_local_message(
        &storage,
        &doomed.account_id,
        &doomed.id,
        1,
        true,
        "delete pending",
    );
    let pending_move = insert_local_message(
        &storage,
        &doomed.account_id,
        &doomed.id,
        2,
        true,
        "move pending",
    );
    let trash: String = storage
        .db
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = 'trash'",
            [&doomed.account_id],
            |row| row.get(0),
        )
        .unwrap();

    storage
        .db
        .execute(
            "INSERT INTO message_deletions (message_id, batch_id, account_id, mailbox_source_id,
                 folder_id, uid_validity, uid, target_folder_id, permanent, due_at, created_at)
             VALUES (?1, 'batch', ?2, 'local', ?3, 1, 1, ?4, 0,
                 '2026-11-01T10:00:05.000Z', '2026-11-01T10:00:00.000Z')",
            rusqlite::params![pending_delete, doomed.account_id, doomed.id, trash],
        )
        .unwrap();
    storage
        .db
        .execute(
            "INSERT INTO message_moves (message_id, batch_id, account_id, mailbox_source_id,
                 folder_id, uid_validity, uid, target_folder_id, due_at, created_at)
             VALUES (?1, 'batch', ?2, 'local', ?3, 1, 2, ?4,
                 '2026-11-01T10:00:05.000Z', '2026-11-01T10:00:00.000Z')",
            rusqlite::params![pending_move, doomed.account_id, doomed.id, elsewhere.id],
        )
        .unwrap();
    storage
        .db
        .execute(
            "UPDATE folders SET unread_count = 1 WHERE id = ?1",
            [&elsewhere.id],
        )
        .unwrap();

    let deleted = storage.delete_local_folder(&doomed.id).unwrap();
    assert_eq!(deleted.moved_messages, 2);
    assert_eq!(
        storage
            .db
            .query_row("SELECT COUNT(*) FROM message_deletions", [], |row| row
                .get::<_, u32>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        storage
            .db
            .query_row("SELECT COUNT(*) FROM message_moves", [], |row| row
                .get::<_, u32>(0))
            .unwrap(),
        0
    );
    let elsewhere_unread: u32 = storage
        .db
        .query_row(
            "SELECT unread_count FROM folders WHERE id = ?1",
            [&elsewhere.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        elsewhere_unread, 0,
        "the taken-back move is no longer counted"
    );

    let visible: u32 = storage
        .db
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE folder_id = ?1 AND remote_state = 'present'",
            [&trash],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(visible, 2, "both messages stay recoverable in Trash");
}

#[test]
fn partial_body_offline_state_and_detached_export_guards() {
    use crate::mail::{BodyState, OfflineState, SyncLinkState};

    assert_eq!(
        OfflineState::derive(BodyState::Ready, true, None, SyncLinkState::Linked),
        (OfflineState::HeadersOnly, false)
    );
    assert_eq!(
        OfflineState::derive(BodyState::Ready, true, None, SyncLinkState::Detached),
        (OfflineState::BodyUnavailable, false)
    );
    assert_eq!(
        OfflineState::derive(BodyState::Ready, true, None, SyncLinkState::LocalOnly),
        (OfflineState::BodyUnavailable, true)
    );
    assert_eq!(
        OfflineState::derive(BodyState::Ready, false, None, SyncLinkState::Linked),
        (OfflineState::OfflineReady, false)
    );

    let directory = TempDir::new().unwrap();
    let mut storage = Storage::open(directory.path()).unwrap();
    let folder = storage.create_local_folder("PartialCheck", None).unwrap();
    let raw = b"From: sender@example.test\r\nSubject: Partial\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nbody\r\n--b\r\nContent-Type: application/pdf; name=\"doc.pdf\"\r\nContent-Disposition: attachment; filename=\"doc.pdf\"\r\nX-MailX-Deferred-Attachment: 4096\r\n\r\n--b--\r\n";
    let (batch, _account_id, _source_id) = storage.start_local_import(&folder.id).unwrap();
    let message_id = Uuid::new_v4().to_string();
    let record = parse_file_header(raw, chrono::Utc::now());
    let blob = storage.put_blob(raw).unwrap();
    let rendered = render(raw, &message_id).unwrap();
    assert_eq!(
        storage
            .import_local_message(&batch, &folder.id, &blob, &message_id, &record, &rendered)
            .unwrap(),
        LocalImportOutcome::Imported
    );
    storage.finish_local_import(&batch, 1, 1, 0, 0).unwrap();

    // Simulate a linked message with a partial body cache (`is_partial = 1`).
    storage
        .db
        .execute(
            "UPDATE messages SET sync_link_state = 'linked' WHERE id = ?1",
            [&message_id],
        )
        .unwrap();
    storage
        .db
        .execute(
            "UPDATE message_bodies SET is_partial = 1 WHERE message_id = ?1",
            [&message_id],
        )
        .unwrap();
    let linked = storage.email_summary(&message_id).unwrap();
    assert_eq!(linked.offline_state, OfflineState::HeadersOnly);
    assert_eq!(
        storage.export_message_blob(&message_id).unwrap_err().code,
        ErrorCode::BodyNotCached,
        "partial bodies must not be exported directly as .eml"
    );

    // Detaching a partial message marks it bodyUnavailable and still blocks .eml export.
    storage
        .db
        .execute(
            "UPDATE messages SET sync_link_state = 'detached' WHERE id = ?1",
            [&message_id],
        )
        .unwrap();
    let detached = storage.email_summary(&message_id).unwrap();
    assert_eq!(detached.offline_state, OfflineState::BodyUnavailable);
    assert_eq!(
        storage.export_message_blob(&message_id).unwrap_err().code,
        ErrorCode::BodyNotCached
    );

    // Upgrading to a full body (`is_partial = 0`) restores OfflineReady and allows export.
    storage
        .db
        .execute(
            "UPDATE message_bodies SET is_partial = 0 WHERE message_id = ?1",
            [&message_id],
        )
        .unwrap();
    let full = storage.email_summary(&message_id).unwrap();
    assert_eq!(full.offline_state, OfflineState::OfflineReady);
    assert!(storage.export_message_blob(&message_id).is_ok());
}
