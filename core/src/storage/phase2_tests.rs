//! Phase 2 acceptance coverage:
//! 1. v53 -> v54 zero-rebuild upgrade, `ews_folder_state` -> `folder_seq` migration,
//!    two consecutive `Storage::open` calls passing `verify_required_tables`, and
//!    EWS stopping `folder_sync_cursors.highest_uid` writes.
//! 2. `origin = 'remote'` sync/backfill/count/replace_folders guardrails and
//!    `ensure_generation` rejection on `origin = 'local'` folders.
//! 3. `OfflineState` truth table (`truncated = 1` stays `OfflineReady`, permanent /
//!    `stale` / `detached` / `local_only` -> `BodyUnavailable` without network retries)
//!    and `authoritative` corruption protection (`BodyFailureCode::Corrupt`).
//! 4. `BlobStore` orphan quarantine (`blobs/orphans/<YYYYMMDD>/`, 30-day pruning,
//!    empty-DB + empty-disk safeguard) + `blob_retirements` settlement (including
//!    already-missing files and shared-hash cross-account cleanup).
//! 5. `authoritative` destruction confirmation guards on `RemoveAccountRequest` and
//!    `UpdateConnectionRequest`, plus atomic `PRAGMA defer_foreign_keys = ON`
//!    `MigrateLocalFolders` source migration keeping local mail and queued local
//!    deletions executable.

use std::sync::{Arc, Mutex};

use chrono::{Duration, TimeZone, Utc};
use rusqlite::{Connection, params};
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use super::{Storage, bodies::StoredBlob, folder_seq, messages::SyncTarget, migrations};
use crate::{
    ErrorCode, LocalFolderSourcePolicy, RemoveAccountRequest,
    accounts::{AccountService, backend::MailBackend, sync_plan::tests::config},
    diagnostics::DiagnosticEvent,
    imap::FolderStatus,
    mail::{
        BodyFailureCode, BodyState, EmailListQuery, FolderRole, Generation, OfflineState,
        PROXY_GENERATION, render::Rendered,
    },
    secrets::test_support::MemorySecrets,
    settings::SyncWindow,
    sync::{bodies::BodyManager, folders::FolderRecord, headers::MessageRecord},
};

fn remote_folder(name: &str, role: FolderRole, unseen: u32, total: u32) -> FolderRecord {
    FolderRecord {
        remote_name: name.into(),
        parent_remote_name: None,
        name: name.into(),
        delimiter: Some("/".into()),
        role,
        selectable: true,
        attributes: vec![],
        status: Some(FolderStatus {
            messages: total,
            unseen,
            uid_next: Some(total + 1),
            uid_validity: Some(10),
        }),
    }
}

fn message_record(uid: u32, subject: &str) -> MessageRecord {
    MessageRecord {
        uid,
        message_id_header: Some(format!("{subject}@example.test")),
        original_message_id: None,
        sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
        in_reply_to: None,
        references_header: None,
        subject: subject.into(),
        from_name: Some("Sender".into()),
        from_address: "sender@example.test".into(),
        to_addresses: vec![],
        cc_addresses: vec![],
        reply_to_addresses: vec![],
        received_at: format!("2026-11-01T10:00:{:02}.000Z", uid % 60),
        sent_at: None,
        size: Some(256),
        is_read: false,
        is_flagged: false,
        flags: vec![],
        has_attachment: false,
        detected_category: crate::mail::MailCategory::Personal,
        is_code_candidate: false,
        list_unsubscribe: None,
    }
}

#[test]
fn v53_upgrade_preserves_root_tables_migrates_ews_seq_and_survives_consecutive_reopens() {
    let directory = TempDir::new().unwrap();
    let db_path = directory.path().join("mailx.sqlite3");
    let (account_rowid, message_rowid) = {
        let mut db = Connection::open(&db_path).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        migrations::apply(&mut db, &migrations::MIGRATIONS[..53]).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at, mail_backend)
             VALUES ('acc-ews', 1, 'Exchange', 'ews@example.test', 'src-1', '2026-11-01T00:00:00.000Z', '2026-11-01T00:00:00.000Z', 'ews');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable, attributes, unread_count, total_count, synced_at)
             VALUES ('fld-ews', 'acc-ews', 'src-1', 'ews-inbox', 'Inbox', 'inbox', 1, '[]', 1, 1, '2026-11-01T00:00:00.000Z');
             INSERT INTO folder_sync_cursors(folder_id, uid_validity, window_start, window_capped, backfill_done, history_complete, highest_uid, updated_at)
             VALUES ('fld-ews', 1, '2026-10-01', 0, 1, 1, 0, '2026-11-01T00:00:00.000Z');
             INSERT INTO ews_folder_state(folder_id, highest_uid) VALUES ('fld-ews', 19);
             INSERT INTO ews_items(folder_id, account_id, mailbox_source_id, item_id, change_key, uid)
             VALUES ('fld-ews', 'acc-ews', 'src-1', 'item-19', 'ck-1', 19);
             INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                 subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                 is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
             VALUES ('msg-19', 'acc-ews', 'src-1', 'fld-ews', 1, 19, 'Existing EWS', 'a@example.test',
                 '[]', '[]', '[]', '2026-11-01T09:00:00.000Z', 0, 0, '[]', 0, 'present', '2026-11-01T09:00:00.000Z');",
        )
        .unwrap();
        let a_rowid: i64 = db
            .query_row("SELECT rowid FROM accounts WHERE id = 'acc-ews'", [], |r| {
                r.get(0)
            })
            .unwrap();
        let m_rowid: i64 = db
            .query_row("SELECT rowid FROM messages WHERE id = 'msg-19'", [], |r| {
                r.get(0)
            })
            .unwrap();
        (a_rowid, m_rowid)
    };

    // First open runs migration 54.
    let mut first_open = Storage::open(directory.path()).unwrap();
    assert_eq!(
        first_open.account_backend("acc-ews").unwrap().backend,
        MailBackend::Ews
    );
    assert_eq!(
        first_open
            .folder_seq_highest_uid("fld-ews", PROXY_GENERATION)
            .unwrap(),
        19
    );
    let target = SyncTarget {
        account_id: "acc-ews".into(),
        mailbox_source_id: "src-1".into(),
        folder_id: "fld-ews".into(),
        uid_validity: PROXY_GENERATION.get(),
    };
    let assigned = first_open
        .ews_assign(&target, &[("item-20".into(), Some("ck-20".into()))])
        .unwrap()
        .unwrap();
    assert_eq!(assigned[0].uid, 20);
    // EWS `store_message_batch` must NOT advance `folder_sync_cursors.highest_uid`.
    first_open
        .store_message_batch(&target, &[message_record(20, "New EWS")], 20)
        .unwrap()
        .unwrap();
    let cursor_highest: u32 = first_open
        .db
        .query_row(
            "SELECT highest_uid FROM folder_sync_cursors WHERE folder_id = 'fld-ews'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cursor_highest, 0);
    assert_eq!(
        first_open
            .folder_seq_highest_uid("fld-ews", PROXY_GENERATION)
            .unwrap(),
        20
    );
    drop(first_open);

    // Second consecutive open runs `verify_required_tables` on all 54 migrations
    // (including migration 34's `ews_folder_state`).
    let second_open = Storage::open(directory.path()).unwrap();
    let (a_after, m_after): (i64, i64) = (
        second_open
            .db
            .query_row("SELECT rowid FROM accounts WHERE id = 'acc-ews'", [], |r| {
                r.get(0)
            })
            .unwrap(),
        second_open
            .db
            .query_row("SELECT rowid FROM messages WHERE id = 'msg-19'", [], |r| {
                r.get(0)
            })
            .unwrap(),
    );
    assert_eq!((a_after, m_after), (account_rowid, message_rowid));
    let ews_retired_rows: i64 = second_open
        .db
        .query_row("SELECT COUNT(*) FROM ews_folder_state", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ews_retired_rows, 0);

    // Monotonicity: emptying messages does not reset `folder_seq.highest_uid`.
    second_open
        .db
        .execute("DELETE FROM messages WHERE folder_id = 'fld-ews'", [])
        .unwrap();
    let next_uid =
        folder_seq::allocate_next(&second_open.db, "fld-ews", Generation::proxy()).unwrap();
    assert_eq!(next_uid, 21);
}

#[test]
fn local_origin_folders_never_enter_sync_or_backfill_and_survive_replace_folders() {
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
                remote_folder("INBOX", FolderRole::Inbox, 1, 1),
                remote_folder("OldRemote", FolderRole::Other, 0, 0),
            ],
        )
        .unwrap();

    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let local_archive = Uuid::new_v4().to_string();
    let local_sent = Uuid::new_v4().to_string();
    for (fid, name, role) in [
        (&local_archive, "Local Archive", "archive"),
        (&local_sent, "Local Sent", "sent"),
    ] {
        db.execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, name, role,
                 selectable, attributes, unread_count, total_count, synced_at, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, '[]', 2, 5, '', 'local')",
            params![
                fid,
                account.id,
                account.mailbox_source_id,
                format!("local:{fid}"),
                name,
                role,
            ],
        )
        .unwrap();
    }
    let local_msg = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
             subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
             is_read, is_flagged, flags, has_attachment, remote_state, updated_at,
             sync_link_state, body_retention, body_state)
         VALUES (?1, ?2, ?3, ?4, 1, 1, 'Saved Local Mail', 'sender@example.test',
             '[]', '[]', '[]', '2026-11-01T10:00:00.000Z', 0, 0, '[]', 0, 'present',
             '2026-11-01T10:00:00.000Z', 'local_only', 'authoritative', 'ready')",
        params![
            local_msg,
            account.id,
            account.mailbox_source_id,
            local_archive
        ],
    )
    .unwrap();

    // 1. `sync_folders` enumerates only `origin = 'remote'` folders.
    let sync_list = service
        .sync_folders(&account.id, &account.mailbox_source_id)
        .unwrap();
    let sync_names: Vec<&str> = sync_list.iter().map(|(_, name)| name.as_str()).collect();
    assert_eq!(sync_names, vec!["INBOX", "OldRemote"]);

    // 2. `ensure_generation` rejects `origin = 'local'` folders and leaves local mail untouched.
    let local_target = SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id: local_archive.clone(),
        uid_validity: 1,
    };
    assert_eq!(
        service
            .ensure_generation(&local_target, "2026-10-01")
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
    assert!(
        service
            .update_folder_counts(
                &account.id,
                &account.mailbox_source_id,
                &local_archive,
                0,
                0,
            )
            .unwrap()
            .is_none()
    );

    // 3. Backfill scheduling and `load_older_folder` skip `origin = 'local'` folders.
    let inbox_id: String = db
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND remote_name = 'INBOX'",
            [&account.id],
            |r| r.get(0),
        )
        .unwrap();
    let inbox_target = SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id: inbox_id,
        uid_validity: 10,
    };
    service
        .ensure_generation(&inbox_target, "2026-10-15")
        .unwrap()
        .unwrap();
    service.finish_backfill(&inbox_target, false).unwrap();
    assert_eq!(
        service.load_older_folder(&local_archive, 30).unwrap(),
        (account.id.clone(), false)
    );
    assert!(
        service
            .schedule_account_backfill(
                &account.id,
                SyncWindow::Days90,
                chrono::NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
            )
            .unwrap()
    );
    let tasks = service.backfill_tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].active_folder_name.as_deref(), Some("INBOX"));

    // 4. `replace_folders` drops `OldRemote` while keeping `Local Archive`, `Local Sent`,
    //    and `local_msg` intact; `mail_folders` reports `counts_known = true` on local folders.
    assert!(
        service
            .store_folders(
                &account.id,
                &account.mailbox_source_id,
                &[remote_folder("INBOX", FolderRole::Inbox, 1, 1)],
            )
            .unwrap()
    );
    let folders = service.mail_folders(&account.id).unwrap();
    let names: Vec<&str> = folders.iter().map(|f| f.name.as_str()).collect();
    assert!(names.contains(&"INBOX"));
    assert!(names.contains(&"Local Archive"));
    assert!(names.contains(&"Local Sent"));
    assert!(!names.contains(&"OldRemote"));
    let archive_meta = folders.iter().find(|f| f.id == local_archive).unwrap();
    assert!(archive_meta.counts_known);
    assert_eq!(
        (archive_meta.unread_count, archive_meta.total_count),
        (2, 5)
    );
    let page = service
        .list_emails(&EmailListQuery {
            folder_id: Some(local_archive),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, local_msg);
    assert!(page.coverage.headers_complete);
}

#[tokio::test]
async fn offline_state_truth_table_and_authoritative_corrupt_protection_prevent_retries() {
    let directory = TempDir::new().unwrap();
    let mut service =
        AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
    let diagnostics: Arc<Mutex<Vec<DiagnosticEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = diagnostics.clone();
    service.set_diagnostics(Some(Arc::new(move |event| {
        captured.lock().unwrap().push(event);
    })));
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
            &[remote_folder("INBOX", FolderRole::Inbox, 0, 4)],
        )
        .unwrap();
    let inbox_id = service
        .sync_folders(&account.id, &account.mailbox_source_id)
        .unwrap()[0]
        .0
        .clone();
    let target = SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id: inbox_id.clone(),
        uid_validity: 10,
    };
    service.ensure_generation(&target, "2026-10-15").unwrap();
    service
        .store_message_batch(
            &target,
            &[
                message_record(1, "Truncated Ready"),
                message_record(2, "Permanent TooLarge"),
                message_record(3, "Detached Missing"),
                message_record(4, "Authoritative Corrupt"),
            ],
            4,
        )
        .unwrap();

    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let id_of = |uid: u32| -> String {
        db.query_row(
            "SELECT id FROM messages WHERE folder_id = ?1 AND uid = ?2",
            params![inbox_id, uid],
            |r| r.get(0),
        )
        .unwrap()
    };
    let m1 = id_of(1);
    let m2 = id_of(2);
    let m3 = id_of(3);
    let m4 = id_of(4);

    // m1: `body_state = 'ready'` with `truncated = 1` must still be `OfflineReady`.
    let id1 = service.body_identity(&m1).unwrap();
    assert!(service.body_begin(&id1).unwrap());
    let blob1 = service
        .body_blobs()
        .put(b"Subject: long\r\n\r\nlong body")
        .unwrap();
    service
        .body_commit(
            &id1,
            &blob1,
            &Rendered {
                plain_text: Some("truncated preview".into()),
                sanitized_html: None,
                links: vec![],
                remote_images_blocked: 0,
                truncated: true,
                parts: vec![],
                list_unsubscribe: None,
            },
        )
        .unwrap();
    let d1 = service.get_email(&m1).unwrap();
    assert!(d1.body.as_ref().unwrap().truncated);
    assert_eq!(d1.summary.offline_state, OfflineState::OfflineReady);

    // m2: transient failure -> `HeadersOnly` (retryable); permanent/stale -> `BodyUnavailable`.
    db.execute(
        "UPDATE messages SET body_state = 'failed', body_failure = 'network' WHERE id = ?1",
        [&m2],
    )
    .unwrap();
    assert_eq!(
        service.get_email(&m2).unwrap().summary.offline_state,
        OfflineState::HeadersOnly
    );
    for non_retryable in ["corrupt", "stale"] {
        db.execute(
            "UPDATE messages SET body_state = 'failed', body_failure = ?2 WHERE id = ?1",
            params![m2, non_retryable],
        )
        .unwrap();
        assert_eq!(
            service.get_email(&m2).unwrap().summary.offline_state,
            OfflineState::BodyUnavailable,
            "{non_retryable}"
        );
        let id2 = service.body_identity(&m2).unwrap();
        assert!(!service.body_can_fetch_remote(&id2).unwrap());
        assert!(!service.body_begin(&id2).unwrap());
    }
    // IMAP reads a message above the whole-message bound through its
    // BODYSTRUCTURE partial plan, so `tooLarge` stays open to an on-demand
    // reading attempt even though no complete offline body is available.
    db.execute(
        "UPDATE messages SET body_state = 'failed', body_failure = 'tooLarge' WHERE id = ?1",
        [&m2],
    )
    .unwrap();
    assert_eq!(
        service.get_email(&m2).unwrap().summary.offline_state,
        OfflineState::BodyUnavailable
    );
    let id2 = service.body_identity(&m2).unwrap();
    assert!(service.body_can_fetch_remote(&id2).unwrap());
    assert!(service.body_begin(&id2).unwrap());
    // Back to a terminal failure for the network-quiet check further down.
    db.execute(
        "UPDATE messages SET body_state = 'failed', body_failure = 'stale' WHERE id = ?1",
        [&m2],
    )
    .unwrap();

    // m3: `detached` with `missing` -> `BodyUnavailable`; `local_only` with `missing`
    //     -> `BodyUnavailable` + `DiagnosticEvent::LocalBodyUnavailable`.
    db.execute(
        "UPDATE messages SET sync_link_state = 'detached', body_state = 'missing', body_failure = NULL WHERE id = ?1",
        [&m3],
    )
    .unwrap();
    assert_eq!(
        service.get_email(&m3).unwrap().summary.offline_state,
        OfflineState::BodyUnavailable
    );
    db.execute(
        "UPDATE messages SET sync_link_state = 'local_only' WHERE id = ?1",
        [&m3],
    )
    .unwrap();
    diagnostics.lock().unwrap().clear();
    assert_eq!(
        service.get_email(&m3).unwrap().summary.offline_state,
        OfflineState::BodyUnavailable
    );
    assert!(
        diagnostics
            .lock()
            .unwrap()
            .contains(&DiagnosticEvent::LocalBodyUnavailable)
    );

    // m4: `authoritative` with missing/damaged blob transitions to `failed(corrupt)`,
    //     never back to `missing`.
    let id4 = service.body_identity(&m4).unwrap();
    assert!(service.body_begin(&id4).unwrap());
    let blob4 = service
        .body_blobs()
        .put(b"Subject: authoritative\r\n\r\nonly local copy")
        .unwrap();
    service
        .body_commit(
            &id4,
            &blob4,
            &Rendered {
                plain_text: Some("only local copy".into()),
                sanitized_html: None,
                links: vec![],
                remote_images_blocked: 0,
                truncated: false,
                parts: vec![],
                list_unsubscribe: None,
            },
        )
        .unwrap();
    db.execute(
        "UPDATE messages SET body_retention = 'authoritative', sync_link_state = 'local_only' WHERE id = ?1",
        [&m4],
    )
    .unwrap();
    // Delete the underlying blob file on disk to simulate local corruption.
    let blob4_path = directory
        .path()
        .join("blobs")
        .join(&blob4.sha256[..2])
        .join(&blob4.sha256);
    std::fs::remove_file(&blob4_path).unwrap();
    diagnostics.lock().unwrap().clear();
    let corrupt_detail = service.get_email(&m4).unwrap();
    assert_eq!(corrupt_detail.summary.body_state, BodyState::Failed);
    assert_eq!(
        corrupt_detail.summary.offline_state,
        OfflineState::BodyUnavailable
    );
    assert_eq!(corrupt_detail.body_failure, Some(BodyFailureCode::Corrupt));
    assert!(corrupt_detail.body.is_none());
    assert!(
        diagnostics
            .lock()
            .unwrap()
            .contains(&DiagnosticEvent::AuthoritativeBodyCorrupt)
    );

    // `BodyManager::fetch` must never open a network connection for `m2`, `m3`, or `m4`.
    let service_arc = Arc::new(Mutex::new(service));
    let manager = BodyManager::new(&service_arc, tokio::runtime::Handle::current(), None);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    manager.set_test_connector(tx);
    for non_fetchable in [&m2, &m3, &m4] {
        let detail = manager.fetch(non_fetchable.clone()).await.unwrap();
        assert_eq!(detail.summary.offline_state, OfflineState::BodyUnavailable);
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn blob_recovery_quarantines_unretired_orphans_and_settles_retirement_tickets() {
    let directory = TempDir::new().unwrap();
    let mut storage = Storage::open(directory.path()).unwrap();
    storage
        .db
        .execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at, mail_backend, protocol_kind)
             VALUES ('a1', 1, 'One', 'one@example.test', 's1', 't', 't', 'imapSmtp', 'imapSmtp'),
                    ('a2', 1, 'Two', 'two@example.test', 's2', 't', 't', 'imapSmtp', 'imapSmtp');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable, attributes, unread_count, total_count, synced_at)
             VALUES ('f1', 'a1', 's1', 'INBOX', 'Inbox', 'inbox', 1, '[]', 0, 1, 't'),
                    ('f2', 'a2', 's2', 'INBOX', 'Inbox', 'inbox', 1, '[]', 0, 1, 't');
             INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                 subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                 is_read, is_flagged, flags, has_attachment, remote_state, updated_at, body_state)
             VALUES ('m1', 'a1', 's1', 'f1', 1, 1, 'Shared', 'x@example.test', '[]', '[]', '[]', 't', 1, 0, '[]', 0, 'present', 't', 'ready'),
                    ('m2', 'a2', 's2', 'f2', 1, 1, 'Shared', 'x@example.test', '[]', '[]', '[]', 't', 1, 0, '[]', 0, 'present', 't', 'ready');",
        )
        .unwrap();

    let shared: StoredBlob = storage.blobs.put(b"shared raw mime").unwrap();
    let retired_orphan: StoredBlob = storage.blobs.put(b"retired raw mime").unwrap();
    let missing_retired_hash = "b".repeat(64);
    let unexpected_orphan: StoredBlob = storage.blobs.put(b"unexpected unretired mime").unwrap();

    for mid in ["m1", "m2"] {
        storage
            .db
            .execute(
                "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
                 VALUES (?1, ?2, ?3, 1, '[]', 0, 0, 't')",
                params![mid, shared.sha256, shared.size as i64],
            )
            .unwrap();
    }
    // Record retirement tickets for:
    // - `shared` (still referenced by `m2` after `a1` is removed),
    // - `retired_orphan` (unreferenced file on disk -> unlink),
    // - `missing_retired_hash` (crash window where unlink already happened -> tolerate NotFound).
    storage
        .db
        .execute("DELETE FROM accounts WHERE id = 'a1'", [])
        .unwrap();
    for sha in [
        shared.sha256.as_str(),
        retired_orphan.sha256.as_str(),
        missing_retired_hash.as_str(),
    ] {
        storage
            .db
            .execute(
                "INSERT INTO blob_retirements (raw_sha256, reason, retired_at) VALUES (?1, 'test', '2026-11-01T00:00:00.000Z')",
                [sha],
            )
            .unwrap();
    }

    let day0 = Utc.with_ymd_and_hms(2026, 11, 1, 12, 0, 0).unwrap();
    let report = storage.recover_bodies_at(day0).unwrap();
    assert_eq!(report.removed_retired, 1);
    assert_eq!(report.quarantined_orphans, 1);
    assert_eq!(
        storage.startup_diagnostics,
        vec![DiagnosticEvent::OrphanBlobsQuarantined { count: 1 }]
    );

    // Shared blob stays readable; retired orphan is unlinked; unexpected orphan is quarantined!
    assert_eq!(storage.blobs.read(&shared).unwrap(), b"shared raw mime");
    assert!(storage.blobs.read(&retired_orphan).is_err());
    assert!(storage.blobs.read(&unexpected_orphan).is_err());
    let quarantined_path = directory
        .path()
        .join("blobs")
        .join("orphans")
        .join("20261101")
        .join(&unexpected_orphan.sha256);
    assert_eq!(
        std::fs::read(&quarantined_path).unwrap(),
        b"unexpected unretired mime"
    );

    // Every `blob_retirements` ticket (including `shared` and `missing_retired_hash`) is cleared!
    let remaining_tickets: i64 = storage
        .db
        .query_row("SELECT COUNT(*) FROM blob_retirements", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining_tickets, 0);

    // Day + 29: quarantine file still kept.
    let report_29 = storage
        .recover_bodies_at(day0 + Duration::days(29))
        .unwrap();
    assert_eq!(report_29.pruned_quarantine_files, 0);
    assert!(quarantined_path.exists());

    // Empty-DB + empty-disk safeguard: if both `message_bodies` and shard blobs become zero,
    // quarantine pruning is skipped even past 30 days!
    storage
        .db
        .execute("DELETE FROM accounts WHERE id = 'a2'", [])
        .unwrap();
    std::fs::remove_file(
        directory
            .path()
            .join("blobs")
            .join(&shared.sha256[..2])
            .join(&shared.sha256),
    )
    .unwrap();
    let guarded_report = storage
        .recover_bodies_at(day0 + Duration::days(35))
        .unwrap();
    assert_eq!(guarded_report.pruned_quarantine_files, 0);
    assert!(quarantined_path.exists());

    // Once normal live state is present, quarantine directories >= 30 days old are pruned.
    let _live = storage.blobs.put(b"active blob").unwrap();
    let pruned_report = storage
        .recover_bodies_at(day0 + Duration::days(35))
        .unwrap();
    assert_eq!(pruned_report.pruned_quarantine_files, 1);
    assert!(!quarantined_path.exists());
}

#[test]
fn authoritative_guards_and_migrate_local_folders_preserve_visibility_and_due_deletions() {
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
    let old_source = account.mailbox_source_id.clone();
    service
        .store_folders(
            &account.id,
            &old_source,
            &[remote_folder("INBOX", FolderRole::Inbox, 1, 1)],
        )
        .unwrap();

    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let remote_inbox: String = db
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND remote_name = 'INBOX'",
            [&account.id],
            |r| r.get(0),
        )
        .unwrap();
    let local_archive = Uuid::new_v4().to_string();
    let local_trash = Uuid::new_v4().to_string();
    for (fid, name, role) in [
        (&local_archive, "Local Archive", "archive"),
        (&local_trash, "Local Trash", "trash"),
    ] {
        db.execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, name, role,
                 selectable, attributes, unread_count, total_count, synced_at, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, '[]', 1, 2, '', 'local')",
            params![
                fid,
                account.id,
                old_source,
                format!("local:{fid}"),
                name,
                role
            ],
        )
        .unwrap();
    }
    db.execute(
        "UPDATE folders SET unread_count = 0, total_count = 0 WHERE id = ?1",
        [&local_trash],
    )
    .unwrap();

    let keep_local_msg = Uuid::new_v4().to_string();
    let deleting_local_msg = Uuid::new_v4().to_string();
    let remote_cache_msg = Uuid::new_v4().to_string();
    for (mid, fid, uid, is_read, link, retention) in [
        (
            &keep_local_msg,
            &local_archive,
            1u32,
            true,
            "local_only",
            "authoritative",
        ),
        (
            &deleting_local_msg,
            &local_archive,
            2u32,
            false,
            "local_only",
            "authoritative",
        ),
        (
            &remote_cache_msg,
            &remote_inbox,
            1u32,
            false,
            "linked",
            "cache",
        ),
    ] {
        db.execute(
            "INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                 subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                 is_read, is_flagged, flags, has_attachment, remote_state, updated_at,
                 sync_link_state, body_retention, body_state)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?1, 'sender@example.test',
                 '[]', '[]', '[]', '2026-11-01T10:00:00.000Z', ?6, 0, '[]', 0, 'present',
                 '2026-11-01T10:00:00.000Z', ?7, ?8, 'ready')",
            params![
                mid, account.id, old_source, fid, uid, is_read, link, retention
            ],
        )
        .unwrap();
    }

    // Queue a 5-second undo deletion on `deleting_local_msg` BEFORE switching mailbox source!
    let t0 = Utc.with_ymd_and_hms(2026, 11, 1, 12, 0, 0).unwrap();
    service
        .schedule_deletion(
            std::slice::from_ref(&deleting_local_msg),
            false,
            t0,
            Duration::seconds(5),
        )
        .unwrap();
    // Remote `claim_due_deletions` must ignore local-folder deletions rather than sending
    // `local:<uuid>` to IMAP `SELECT` or abandoning them.
    assert_eq!(
        service
            .claim_due_deletions(&account.id, t0 + Duration::seconds(6))
            .unwrap(),
        (vec![], 0)
    );

    // 1. Account removal without confirmation is blocked with `affected_count = Some(2)`.
    let remove_err = service
        .remove(RemoveAccountRequest {
            account_id: account.id.clone(),
            expected_revision: account.revision,
            confirm_authoritative_destroy: false,
        })
        .unwrap_err();
    assert_eq!(
        remove_err.code,
        ErrorCode::AuthoritativeDestroyConfirmationRequired
    );
    assert_eq!(remove_err.affected_count, Some(2));

    // 2. Switching IMAP host (`mailbox_source_id` changes) with `Reject`
    //    without `confirm_authoritative_destroy` is blocked.
    let make_update = |revision: u32,
                       policy: LocalFolderSourcePolicy,
                       confirm: bool|
     -> crate::UpdateConnectionRequest {
        let mut conn = config(json!({ "kind": "direct" }));
        conn.as_object_mut().unwrap().remove("displayName");
        conn.as_object_mut().unwrap().remove("color");
        conn["imap"]["host"] = json!("imap.migrated.example");
        conn["authentication"]["password"] =
            json!({ "action": "replace", "value": "migrated-secret" });
        serde_json::from_value(json!({
            "accountId": account.id,
            "expectedRevision": revision,
            "connection": conn,
            "localFolderSourcePolicy": policy,
            "confirmAuthoritativeDestroy": confirm,
        }))
        .unwrap()
    };
    let err = service
        .update_connection(make_update(
            account.revision,
            LocalFolderSourcePolicy::Reject,
            false,
        ))
        .unwrap_err();
    assert_eq!(
        err.code,
        ErrorCode::AuthoritativeDestroyConfirmationRequired
    );
    assert_eq!(err.affected_count, Some(2));

    // 3. If an `origin = 'remote'` folder ALSO has an unmigrated `authoritative` message,
    //    `MigrateLocalFolders` still demands `confirm_authoritative_destroy: true`!
    db.execute(
        "UPDATE messages SET body_retention = 'authoritative' WHERE id = ?1",
        [&remote_cache_msg],
    )
    .unwrap();
    let remote_guard = service
        .update_connection(make_update(
            account.revision,
            LocalFolderSourcePolicy::MigrateLocalFolders,
            false,
        ))
        .unwrap_err();
    assert_eq!(
        remote_guard.code,
        ErrorCode::AuthoritativeDestroyConfirmationRequired
    );
    assert_eq!(remote_guard.affected_count, Some(1));
    db.execute(
        "UPDATE messages SET body_retention = 'cache' WHERE id = ?1",
        [&remote_cache_msg],
    )
    .unwrap();

    // 4. `MigrateLocalFolders` when all `authoritative` messages are in `origin = 'local'`
    //    folders succeeds without `confirm_authoritative_destroy`, with zero FK violations!
    let migrated = service
        .update_connection(make_update(
            account.revision,
            LocalFolderSourcePolicy::MigrateLocalFolders,
            false,
        ))
        .unwrap();
    assert_ne!(migrated.mailbox_source_id, old_source);
    assert!(
        db.prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query([])
            .unwrap()
            .next()
            .unwrap()
            .is_none()
    );

    // Remote inbox from old source was removed; local folders & local messages remain visible!
    let folders_after = service.mail_folders(&account.id).unwrap();
    assert_eq!(folders_after.len(), 2);
    assert_eq!(
        service
            .list_emails(&EmailListQuery {
                folder_id: Some(local_archive.clone()),
                ..Default::default()
            })
            .unwrap()
            .items
            .iter()
            .map(|i| i.id.clone())
            .collect::<Vec<_>>(),
        vec![keep_local_msg.clone()]
    );

    // 5. Once the 5-second undo window expires, the queued local deletion migrated to the
    //    new `mailbox_source_id` executes cleanly and lands in `Local Trash`!
    let report = service
        .execute_local_deletions(&account.id, t0 + Duration::seconds(6))
        .unwrap();
    assert_eq!(report.moved_to_trash, 1);
    assert_eq!(report.abandoned, 0);
    let trashed = service
        .list_emails(&EmailListQuery {
            folder_id: Some(local_trash),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(trashed.items.len(), 1);
    assert_eq!(trashed.items[0].id, deleting_local_msg);

    // 6. Explicit `confirm_authoritative_destroy: true` allows removing the account.
    let removed = service
        .remove(RemoveAccountRequest {
            account_id: account.id,
            expected_revision: migrated.revision,
            confirm_authoritative_destroy: true,
        })
        .unwrap();
    assert!(removed.draft_ids.is_empty());
}
