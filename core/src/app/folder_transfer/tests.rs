use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, params};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use super::*;
use crate::accounts::types::TlsMode;
use crate::events::CoreEvent;
use crate::imap::{self, ImapLogin, ProtocolCredential};
use crate::mail::mbox::MboxrdReader;
use crate::mail::{BodyFailureCode, FolderBackupStatus, FolderExportStatus, FolderTransferPhase};
use crate::secrets::SecretValue;

type RecordedEvents = Arc<Mutex<Vec<FolderTransferProgress>>>;

fn fixture_with_events(
    raws: &[&[u8]],
) -> (
    TempDir,
    MailxCore,
    Vec<String>,
    String,
    Connection,
    RecordedEvents,
) {
    let dir = TempDir::new().unwrap();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let sink_events = recorded.clone();
    let events: crate::events::Events = Arc::new(move |event: &CoreEvent| {
        if let CoreEvent::FolderTransfer(progress) = event {
            sink_events.lock().unwrap().push(progress.clone());
        }
    });
    let (core, ids) = {
        let core = MailxCore::open(
            dir.path(),
            Arc::new(crate::secrets::test_support::MemorySecrets::default()),
            tokio::runtime::Handle::current(),
            events,
        )
        .unwrap();
        let ids = core.with_accounts_for_test(|service| {
            let account = crate::sync::bodies::tests::create_account(service, "fixture");
            let sizes: Vec<Option<u32>> = raws.iter().map(|raw| Some(raw.len() as u32)).collect();
            let (_target, ids) = crate::sync::bodies::tests::seed(service, &account, &sizes);
            let blobs = service.body_blobs();
            for (id, raw) in ids.iter().zip(raws.iter()) {
                let identity = service.body_identity(id).unwrap();
                let rendered = crate::mail::render::render(raw, id).unwrap();
                let blob = blobs.put(raw).unwrap();
                assert!(service.body_begin(&identity).unwrap());
                assert!(service.body_commit(&identity, &blob, &rendered).unwrap());
            }
            ids
        });
        (core, ids)
    };
    let db = Connection::open(dir.path().join("mailx.sqlite3")).unwrap();
    let folder_id: String = db
        .query_row(
            "SELECT folder_id FROM messages WHERE id = ?1",
            [&ids[0]],
            |row| row.get(0),
        )
        .unwrap();
    (dir, core, ids, folder_id, db, recorded)
}

async fn install_imap_server(
    core: &MailxCore,
    validity: u32,
    bodies: HashMap<u32, Vec<u8>>,
    fail_auth: bool,
) -> tokio::task::JoinHandle<()> {
    let (connector, mut requests) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(connector);
    tokio::spawn(async move {
        let mut tasks = Vec::new();
        while let Some(reply) = requests.recv().await {
            if fail_auth {
                let _ = reply.send(Err(imap::ImapError::Authentication("rejected".into())));
                continue;
            }
            let (client, server) = tokio::io::duplex(64 * 1024);
            let bodies = bodies.clone();
            let task = tokio::spawn(async move {
                let mut reader = BufReader::new(server);
                let _ = reader.get_mut().write_all(b"* OK synthetic\r\n").await;
                let mut line = String::new();
                loop {
                    line.clear();
                    let read = match reader.read_line(&mut line).await {
                        Ok(n) if n > 0 => n,
                        _ => break,
                    };
                    let _ = read;
                    let trimmed = line.trim_end();
                    let Some((tag, cmd)) = trimmed.split_once(' ') else {
                        break;
                    };
                    if cmd.starts_with("LOGIN ") {
                        let _ = reader
                            .get_mut()
                            .write_all(format!("{tag} OK\r\n").as_bytes())
                            .await;
                    } else if cmd == "CAPABILITY" {
                        let _ = reader
                            .get_mut()
                            .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n").as_bytes())
                            .await;
                    } else if cmd.starts_with("EXAMINE ") {
                        let _ = reader
                            .get_mut()
                            .write_all(
                                format!(
                                    "* OK [UIDVALIDITY {validity}]\r\n{tag} OK [READ-ONLY]\r\n"
                                )
                                .as_bytes(),
                            )
                            .await;
                    } else if let Some(rest) = cmd.strip_prefix("UID FETCH ") {
                        let uid: u32 = rest
                            .split_whitespace()
                            .next()
                            .and_then(|raw| raw.parse().ok())
                            .unwrap_or(0);
                        if let Some(raw) = bodies.get(&uid) {
                            let mut response =
                                format!("* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n", raw.len())
                                    .into_bytes();
                            response.extend_from_slice(raw);
                            response.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
                            let _ = reader.get_mut().write_all(&response).await;
                        } else {
                            let _ = reader
                                .get_mut()
                                .write_all(format!("{tag} NO missing\r\n").as_bytes())
                                .await;
                        }
                    } else if cmd == "LOGOUT" {
                        let _ = reader
                            .get_mut()
                            .write_all(format!("* BYE\r\n{tag} OK\r\n").as_bytes())
                            .await;
                        break;
                    } else {
                        let _ = reader
                            .get_mut()
                            .write_all(format!("{tag} OK\r\n").as_bytes())
                            .await;
                    }
                }
            });
            let login = ImapLogin {
                host: "imap.example.test".into(),
                port: 993,
                tls: TlsMode::Implicit,
                username: "fixture".into(),
                credential: ProtocolCredential::Password(SecretValue::new(
                    "synthetic-password".into(),
                )),
                trusted_certificate: None,
            };
            let session = imap::test_body_session(Box::new(client), &login)
                .await
                .unwrap();
            tasks.push(task);
            let _ = reply.send(Ok(session));
        }
        for task in tasks {
            let _ = task.await;
        }
    })
}

fn message_uid_and_validity(db: &Connection, id: &str) -> (u32, u32) {
    db.query_row(
        "SELECT uid, uid_validity FROM messages WHERE id = ?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

fn clear_cached_body(db: &Connection, id: &str) {
    db.execute("DELETE FROM message_parts WHERE message_id = ?1", [id])
        .unwrap();
    db.execute("DELETE FROM message_bodies WHERE message_id = ?1", [id])
        .unwrap();
    db.execute(
        "UPDATE messages SET body_state = 'missing', body_failure = NULL WHERE id = ?1",
        [id],
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_export_streams_mboxrd_and_fetches_missing_and_partial_bodies() {
    let raw_ready: &[u8] =
        b"From: sender@example.test\r\nSubject: Ready\r\n\r\nFrom start\r\n>From quoted\r\n";
    let raw_missing: &[u8] =
        b"From: bob@example.test\r\nSubject: Missing\r\n\r\nFetched whole body.\r\n";
    let raw_partial_stub: &[u8] =
        b"From: carol@example.test\r\nSubject: Partial\r\n\r\nStub only.\r\n";
    let raw_partial_full: &[u8] =
        b"From: carol@example.test\r\nSubject: Partial\r\n\r\nUpgraded full body.\r\n";
    let (_dir, core, ids, folder_id, db, events) =
        fixture_with_events(&[raw_ready, raw_missing, raw_partial_stub]);

    // Sanitize an unsafe envelope address on the ready message.
    db.execute(
        "UPDATE messages SET from_address = ?2, is_read = 0, is_flagged = 1 WHERE id = ?1",
        params![ids[0], "evil@example.test\r\nFrom injected@x.test"],
    )
    .unwrap();
    // Mark message 1 as missing so export must fetch it via BODY.PEEK[].
    clear_cached_body(&db, &ids[1]);
    db.execute("UPDATE messages SET is_read = 0 WHERE id = ?1", [&ids[1]])
        .unwrap();
    // Mark message 2 as partial (`is_partial = 1`) so export must upgrade it.
    db.execute(
        "UPDATE message_bodies SET is_partial = 1 WHERE message_id = ?1",
        [&ids[2]],
    )
    .unwrap();

    let (uid_missing, validity) = message_uid_and_validity(&db, &ids[1]);
    let (uid_partial, _) = message_uid_and_validity(&db, &ids[2]);
    let mut server_bodies = HashMap::new();
    server_bodies.insert(uid_missing, raw_missing.to_vec());
    server_bodies.insert(uid_partial, raw_partial_full.to_vec());
    let _server = install_imap_server(&core, validity, server_bodies, false).await;

    let mut chunks = Vec::new();
    let outcome = core
        .export_folder_mbox_streaming(&folder_id, None, |chunk| {
            chunks.push(chunk);
            async { Ok(()) }
        })
        .await
        .unwrap();

    assert_eq!(outcome.status, FolderExportStatus::Saved);
    assert_eq!(outcome.total_count, 3);
    assert_eq!(outcome.exported_count, 3);
    assert_eq!(outcome.skipped_count, 0);
    assert!(outcome.failure_reasons.is_empty());
    assert_eq!(chunks.len(), 3, "each message is streamed as its own chunk");

    let combined: Vec<u8> = chunks.into_iter().flatten().collect();
    let combined_text = String::from_utf8_lossy(&combined);
    assert!(
        combined_text.contains("From MAILER-DAEMON "),
        "unsafe envelope address must fall back to MAILER-DAEMON: {combined_text}"
    );
    assert!(!combined_text.contains("From injected@x.test"));

    let mut reader = MboxrdReader::new(Cursor::new(&combined));
    let mut round_tripped = Vec::new();
    while let Some(msg) = reader.next_message().unwrap() {
        round_tripped.push(msg);
    }
    assert_eq!(
        round_tripped,
        vec![
            raw_ready.to_vec(),
            raw_missing.to_vec(),
            raw_partial_full.to_vec()
        ]
    );

    // Read/starred flags must remain unchanged.
    let (read0, flagged0): (bool, bool) = db
        .query_row(
            "SELECT is_read, is_flagged FROM messages WHERE id = ?1",
            [&ids[0]],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let read1: bool = db
        .query_row(
            "SELECT is_read FROM messages WHERE id = ?1",
            [&ids[1]],
            |row| row.get(0),
        )
        .unwrap();
    let partial2: bool = db
        .query_row(
            "SELECT is_partial FROM message_bodies WHERE message_id = ?1",
            [&ids[2]],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!read0 && flagged0 && !read1);
    assert!(!partial2, "partial message should now be upgraded to full");

    let recorded = events.lock().unwrap();
    assert!(
        recorded
            .iter()
            .any(|e| e.phase == FolderTransferPhase::Preparing)
    );
    assert!(
        recorded
            .iter()
            .any(|e| e.phase == FolderTransferPhase::Complete)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_export_skips_permanent_failures_and_detached_missing_bodies() {
    let raw: &[u8] = b"From: alice@example.test\r\nSubject: OK\r\n\r\nGood message.\r\n";
    let (_dir, core, ids, folder_id, db, _events) = fixture_with_events(&[raw, raw, raw]);

    clear_cached_body(&db, &ids[1]);
    db.execute(
        "UPDATE messages SET body_state = 'failed', body_failure = 'tooLarge' WHERE id = ?1",
        [&ids[1]],
    )
    .unwrap();
    clear_cached_body(&db, &ids[2]);
    db.execute(
        "UPDATE messages SET sync_link_state = 'detached' WHERE id = ?1",
        [&ids[2]],
    )
    .unwrap();

    let mut streamed = Vec::new();
    let outcome = core
        .export_folder_mbox_streaming(&folder_id, None, |chunk| {
            streamed.push(chunk);
            async { Ok(()) }
        })
        .await
        .unwrap();

    assert_eq!(outcome.status, FolderExportStatus::Saved);
    assert_eq!(outcome.total_count, 3);
    assert_eq!(outcome.exported_count, 1);
    assert_eq!(outcome.skipped_count, 2);
    assert_eq!(streamed.len(), 1);
    assert!(
        outcome
            .failure_reasons
            .iter()
            .any(|r| r.code == BodyFailureCode::TooLarge && r.count == 1)
    );
    assert!(
        outcome
            .failure_reasons
            .iter()
            .any(|r| r.code == BodyFailureCode::Stale && r.count == 1)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_export_aborts_on_auth_failure_and_supports_pre_start_cancel() {
    let raw: &[u8] = b"From: alice@example.test\r\nSubject: NeedsAuth\r\n\r\nbody\r\n";
    let (_dir, core, ids, folder_id, db, _events) = fixture_with_events(&[raw]);
    clear_cached_body(&db, &ids[0]);
    let (_, validity) = message_uid_and_validity(&db, &ids[0]);
    let _server = install_imap_server(&core, validity, HashMap::new(), true).await;

    let err = core
        .export_folder_mbox_streaming(&folder_id, None, |_| async { Ok(()) })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Authentication);

    // Pre-start cancel tombstone cancels the job before emitting any chunk.
    let job_id = uuid::Uuid::new_v4().to_string();
    assert!(!core.cancel_folder_transfer(&job_id).unwrap());
    let mut writes = 0usize;
    let outcome = core
        .export_folder_mbox_streaming(&folder_id, Some(&job_id), |_| {
            writes += 1;
            async { Ok(()) }
        })
        .await
        .unwrap();
    assert_eq!(outcome.status, FolderExportStatus::Cancelled);
    assert_eq!(writes, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prepare_and_fetch_folder_export_returns_ready_for_web_streaming() {
    let raw: &[u8] = b"From: alice@example.test\r\nSubject: WebReady\r\n\r\nWeb body.\r\n";
    let (_dir, core, ids, folder_id, db, _events) = fixture_with_events(&[raw]);
    clear_cached_body(&db, &ids[0]);
    let (uid, validity) = message_uid_and_validity(&db, &ids[0]);
    let mut server_bodies = HashMap::new();
    server_bodies.insert(uid, raw.to_vec());
    let _server = install_imap_server(&core, validity, server_bodies, false).await;

    let outcome = core
        .prepare_and_fetch_folder_export(&folder_id, None)
        .await
        .unwrap();
    assert_eq!(outcome.status, FolderExportStatus::Ready);
    assert_eq!(outcome.exported_count, 1);

    let plan = core.prepare_folder_export(&folder_id).unwrap();
    assert!(!plan.is_empty());
    let mut out = Vec::new();
    core.stream_folder_export(plan, |chunk| {
        out.extend_from_slice(&chunk);
        Ok::<(), ()>(())
    })
    .unwrap()
    .unwrap();
    assert!(String::from_utf8_lossy(&out).contains("Web body."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backup_folder_copies_with_shared_blobs_handles_duplicates_and_empty_folders() {
    let raw_a: &[u8] = b"From: alice@example.test\r\nSubject: Alpha\r\n\r\nFirst backup.\r\n";
    let raw_b: &[u8] = b"From: bob@example.test\r\nSubject: Beta\r\n\r\nSecond backup.\r\n";
    let (_dir, core, ids, folder_id, db, _events) = fixture_with_events(&[raw_a, raw_b]);
    db.execute("UPDATE messages SET is_read = 1 WHERE id = ?1", [&ids[0]])
        .unwrap();
    clear_cached_body(&db, &ids[1]);
    db.execute("UPDATE messages SET is_read = 0 WHERE id = ?1", [&ids[1]])
        .unwrap();
    let (uid_b, validity) = message_uid_and_validity(&db, &ids[1]);
    let mut server_bodies = HashMap::new();
    server_bodies.insert(uid_b, raw_b.to_vec());
    let _server = install_imap_server(&core, validity, server_bodies, false).await;

    let first = core.backup_folder_to_local(&folder_id, None).await.unwrap();
    assert_eq!(first.status, FolderBackupStatus::Complete);
    assert_eq!(first.backed_up_count, 2);
    assert_eq!(first.total_count, 2);
    let target = first.target_folder.unwrap();
    assert_eq!(target.name, "INBOX");
    assert_eq!(target.total_count, 2);
    assert_eq!(target.unread_count, 1);

    // Copies are `local_only` + `authoritative` and reuse the source's raw_sha256.
    let src_hashes: Vec<String> = db
        .prepare(
            "SELECT b.raw_sha256 FROM message_bodies b
             JOIN messages m ON m.id = b.message_id
             WHERE m.folder_id = ?1 ORDER BY m.received_at, m.uid",
        )
        .unwrap()
        .query_map([&folder_id], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let dst_rows: Vec<(String, String, String)> = db
        .prepare(
            "SELECT m.sync_link_state, m.body_retention, b.raw_sha256
             FROM messages m JOIN message_bodies b ON b.message_id = m.id
             WHERE m.folder_id = ?1 ORDER BY m.received_at, m.uid",
        )
        .unwrap()
        .query_map([&target.id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(dst_rows.len(), 2);
    for (idx, (link, retention, hash)) in dst_rows.iter().enumerate() {
        assert_eq!(link, "local_only");
        assert_eq!(retention, "authoritative");
        assert_eq!(hash, &src_hashes[idx]);
    }
    // Originals stay untouched.
    let src_count: u32 = db
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE folder_id = ?1 AND remote_state = 'present'",
            [&folder_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(src_count, 2);

    // Second backup handles case-insensitive duplicate naming.
    let second = core.backup_folder_to_local(&folder_id, None).await.unwrap();
    let second_target = second.target_folder.unwrap();
    assert_eq!(second_target.name, "INBOX (2)");

    // Backing up a local container folder is rejected.
    let local_err = core
        .backup_folder_to_local(&target.id, None)
        .await
        .unwrap_err();
    assert_eq!(local_err.code, ErrorCode::Unsupported);

    // Pre-start cancel creates no empty backup folder.
    let cancel_job = uuid::Uuid::new_v4().to_string();
    core.cancel_folder_transfer(&cancel_job).unwrap();
    let cancelled = core
        .backup_folder_to_local(&folder_id, Some(&cancel_job))
        .await
        .unwrap();
    assert_eq!(cancelled.status, FolderBackupStatus::Cancelled);
    assert!(cancelled.target_folder.is_none());

    // Empty remote folder exports 0 bytes and backs up to an empty local folder.
    db.execute("DELETE FROM messages WHERE folder_id = ?1", [&folder_id])
        .unwrap();
    let empty_export = core
        .export_folder_mbox_streaming(&folder_id, None, |_| async {
            panic!("empty folder must not emit chunks")
        })
        .await
        .unwrap();
    assert_eq!(empty_export.status, FolderExportStatus::Saved);
    assert_eq!(empty_export.exported_count, 0);
    assert_eq!(empty_export.bytes_written, 0);

    let empty_backup = core.backup_folder_to_local(&folder_id, None).await.unwrap();
    assert_eq!(empty_backup.status, FolderBackupStatus::Complete);
    assert_eq!(empty_backup.backed_up_count, 0);
    assert_eq!(empty_backup.target_folder.unwrap().name, "INBOX (3)");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backup_folder_commits_across_multiple_batches() {
    let raw: &[u8] = b"From: alice@example.test\r\nSubject: Batch\r\n\r\nBatch body.\r\n";
    let dir = TempDir::new().unwrap();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let sink_events = recorded.clone();
    let events: crate::events::Events = Arc::new(move |event: &CoreEvent| {
        if let CoreEvent::FolderTransfer(progress) = event {
            sink_events.lock().unwrap().push(progress.clone());
        }
    });
    let core = MailxCore::open(
        dir.path(),
        Arc::new(crate::secrets::test_support::MemorySecrets::default()),
        tokio::runtime::Handle::current(),
        events,
    )
    .unwrap();
    let (folder_id, ids) = core.with_accounts_for_test(|service| {
        let account = crate::sync::bodies::tests::create_account(service, "batch");
        service
            .store_folders(
                &account.id,
                &account.mailbox_source_id,
                &[crate::sync::folders::FolderRecord {
                    remote_name: "INBOX".into(),
                    parent_remote_name: None,
                    name: "INBOX".into(),
                    delimiter: Some("/".into()),
                    role: crate::mail::FolderRole::Inbox,
                    selectable: true,
                    attributes: Vec::new(),
                    status: Some(imap::FolderStatus {
                        messages: 55,
                        unseen: 27,
                        uid_next: Some(56),
                        uid_validity: Some(7),
                        highest_modseq: None,
                    }),
                }],
            )
            .unwrap();
        let folder_id = service
            .sync_folders(&account.id, &account.mailbox_source_id)
            .unwrap()[0]
            .0
            .clone();
        let target = crate::accounts::messages::SyncTarget {
            account_id: account.id.clone(),
            mailbox_source_id: account.mailbox_source_id.clone(),
            folder_id: folder_id.clone(),
            uid_validity: 7,
        };
        service.ensure_generation(&target, "2026-09-19").unwrap();
        let records: Vec<_> = (0..55u32)
            .map(|index| crate::sync::headers::MessageRecord {
                uid: index + 1,
                message_id_header: Some(format!("batch-{index}@example.test")),
                original_message_id: None,
                provider_identity: None,
                sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
                in_reply_to: None,
                references_header: None,
                subject: format!("Batch {index}"),
                from_name: None,
                from_address: "alice@example.test".into(),
                to_addresses: Vec::new(),
                cc_addresses: Vec::new(),
                reply_to_addresses: Vec::new(),
                received_at: "2026-10-19T00:00:00.000Z".into(),
                sent_at: None,
                size: Some(raw.len() as u32),
                is_read: index % 2 == 0,
                is_flagged: false,
                flags: Vec::new(),
                has_attachment: false,
                detected_category: crate::mail::MailCategory::personal(),
                is_code_candidate: false,
                list_unsubscribe: None,
                list_unsubscribe_post: None,
            })
            .collect();
        service.store_message_batch(&target, &records, 55).unwrap();
        let ids = service
            .list_emails(&crate::mail::EmailListQuery {
                folder_id: Some(folder_id.clone()),
                limit: Some(100),
                ..crate::mail::EmailListQuery::default()
            })
            .unwrap()
            .items
            .into_iter()
            .map(|item| item.id)
            .collect::<Vec<_>>();
        let blobs = service.body_blobs();
        let blob = blobs.put(raw).unwrap();
        for id in &ids {
            let identity = service.body_identity(id).unwrap();
            let rendered = crate::mail::render::render(raw, id).unwrap();
            assert!(service.body_begin(&identity).unwrap());
            assert!(service.body_commit(&identity, &blob, &rendered).unwrap());
        }
        (folder_id, ids)
    });
    assert_eq!(ids.len(), 55);
    let outcome = core.backup_folder_to_local(&folder_id, None).await.unwrap();
    assert_eq!(outcome.status, FolderBackupStatus::Complete);
    assert_eq!(outcome.total_count, 55);
    assert_eq!(outcome.backed_up_count, 55);
    assert_eq!(outcome.skipped_count, 0);
    let target = outcome.target_folder.unwrap();
    assert_eq!(target.total_count, 55);
    assert_eq!(target.unread_count, 27);
    let recorded = recorded.lock().unwrap();
    assert!(
        recorded
            .iter()
            .any(|e| e.phase == FolderTransferPhase::Complete && e.done == 55)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejects_virtual_mirror_and_non_selectable_folders() {
    let raw: &[u8] = b"From: alice@example.test\r\nSubject: Hi\r\n\r\nbody\r\n";
    let (_dir, core, _ids, folder_id, db, _events) = fixture_with_events(&[raw]);

    db.execute(
        "UPDATE folders SET attributes = '[\"\\\\Starred\"]' WHERE id = ?1",
        [&folder_id],
    )
    .unwrap();
    assert_eq!(
        core.export_folder_mbox_streaming(&folder_id, None, |_| async { Ok(()) })
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        core.backup_folder_to_local(&folder_id, None)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );

    db.execute(
        "UPDATE folders SET attributes = '[]', selectable = 0 WHERE id = ?1",
        [&folder_id],
    )
    .unwrap();
    assert_eq!(
        core.prepare_folder_export(&folder_id).unwrap_err().code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        core.backup_folder_to_local(&folder_id, None)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_export_skips_message_deleted_or_evicted_mid_export() {
    let raw0: &[u8] = b"From: alice@example.test\r\nSubject: First\r\n\r\nKeep first.\r\n";
    let raw1: &[u8] = b"From: bob@example.test\r\nSubject: Vanished\r\n\r\nGone mid export.\r\n";
    let raw2: &[u8] = b"From: carol@example.test\r\nSubject: Third\r\n\r\nKeep third.\r\n";
    let (_dir, core, ids, folder_id, db, _events) = fixture_with_events(&[raw0, raw1, raw2]);

    let mut written = 0usize;
    let mut combined = Vec::new();
    let outcome = core
        .export_folder_mbox_streaming(&folder_id, None, |chunk| {
            written += 1;
            if written == 1 {
                // Simulate message 1 being deleted/evicted after snapshot planning
                // and before its blob is read for streaming.
                db.execute("DELETE FROM message_parts WHERE message_id = ?1", [&ids[1]])
                    .unwrap();
                db.execute(
                    "DELETE FROM message_bodies WHERE message_id = ?1",
                    [&ids[1]],
                )
                .unwrap();
                db.execute("DELETE FROM messages WHERE id = ?1", [&ids[1]])
                    .unwrap();
            }
            combined.extend_from_slice(&chunk);
            async { Ok(()) }
        })
        .await
        .unwrap();

    assert_eq!(outcome.status, FolderExportStatus::Saved);
    assert_eq!(outcome.total_count, 3);
    assert_eq!(outcome.exported_count, 2);
    assert_eq!(outcome.skipped_count, 1);
    assert!(
        outcome
            .failure_reasons
            .iter()
            .any(|r| r.code == BodyFailureCode::Stale && r.count == 1)
    );
    let mut reader = MboxrdReader::new(Cursor::new(&combined));
    let mut round_tripped = Vec::new();
    while let Some(msg) = reader.next_message().unwrap() {
        round_tripped.push(msg);
    }
    assert_eq!(round_tripped, vec![raw0.to_vec(), raw2.to_vec()]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_export_mid_flight_aborts_unshared_fetch_and_releases_semaphore() {
    let raw_hang: &[u8] = b"From: alice@example.test\r\nSubject: Hung\r\n\r\nSlow body.\r\n";
    let raw_next: &[u8] = b"From: bob@example.test\r\nSubject: Fast\r\n\r\nFast body.\r\n";
    let (_dir, core, ids, folder_id, db, _events) = fixture_with_events(&[raw_hang, raw_next]);
    clear_cached_body(&db, &ids[0]);
    clear_cached_body(&db, &ids[1]);

    let (uid_hang, validity) = message_uid_and_validity(&db, &ids[0]);
    let (uid_next, _) = message_uid_and_validity(&db, &ids[1]);
    let fetch_started = Arc::new(tokio::sync::Notify::new());
    let release_hung = Arc::new(tokio::sync::Notify::new());

    let (connector, mut requests) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(connector);
    let fetch_started_srv = fetch_started.clone();
    let release_hung_srv = release_hung.clone();
    let raw_next_vec = raw_next.to_vec();
    let _server = tokio::spawn(async move {
        let mut tasks = Vec::new();
        while let Some(reply) = requests.recv().await {
            let (client, server) = tokio::io::duplex(64 * 1024);
            let fetch_started_conn = fetch_started_srv.clone();
            let release_hung_conn = release_hung_srv.clone();
            let raw_next_conn = raw_next_vec.clone();
            let task = tokio::spawn(async move {
                let mut reader = BufReader::new(server);
                let _ = reader.get_mut().write_all(b"* OK synthetic\r\n").await;
                let mut line = String::new();
                loop {
                    line.clear();
                    let read = match reader.read_line(&mut line).await {
                        Ok(n) if n > 0 => n,
                        _ => break,
                    };
                    let _ = read;
                    let trimmed = line.trim_end();
                    let Some((tag, cmd)) = trimmed.split_once(' ') else {
                        break;
                    };
                    if cmd.starts_with("EXAMINE ") {
                        let _ = reader
                            .get_mut()
                            .write_all(
                                format!(
                                    "* OK [UIDVALIDITY {validity}]\r\n{tag} OK [READ-ONLY]\r\n"
                                )
                                .as_bytes(),
                            )
                            .await;
                    } else if let Some(rest) = cmd.strip_prefix("UID FETCH ") {
                        let uid: u32 = rest
                            .split_whitespace()
                            .next()
                            .and_then(|raw| raw.parse().ok())
                            .unwrap_or(0);
                        if uid == uid_hang {
                            fetch_started_conn.notify_waiters();
                            release_hung_conn.notified().await;
                            let _ = reader
                                .get_mut()
                                .write_all(format!("{tag} NO aborted\r\n").as_bytes())
                                .await;
                        } else if uid == uid_next {
                            let mut response = format!(
                                "* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n",
                                raw_next_conn.len()
                            )
                            .into_bytes();
                            response.extend_from_slice(&raw_next_conn);
                            response.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
                            let _ = reader.get_mut().write_all(&response).await;
                        } else {
                            let _ = reader
                                .get_mut()
                                .write_all(format!("{tag} NO missing\r\n").as_bytes())
                                .await;
                        }
                    } else if cmd == "LOGOUT" {
                        let _ = reader
                            .get_mut()
                            .write_all(format!("* BYE\r\n{tag} OK\r\n").as_bytes())
                            .await;
                        break;
                    } else {
                        let _ = reader
                            .get_mut()
                            .write_all(format!("{tag} OK\r\n").as_bytes())
                            .await;
                    }
                }
            });
            let login = ImapLogin {
                host: "imap.example.test".into(),
                port: 993,
                tls: TlsMode::Implicit,
                username: "fixture".into(),
                credential: ProtocolCredential::Password(SecretValue::new(
                    "synthetic-password".into(),
                )),
                trusted_certificate: None,
            };
            let session = imap::test_body_session(Box::new(client), &login)
                .await
                .unwrap();
            tasks.push(task);
            let _ = reply.send(Ok(session));
        }
        for task in tasks {
            let _ = task.await;
        }
    });

    let job_id = uuid::Uuid::new_v4().to_string();
    let core_for_task = core.clone();
    let folder_id_for_task = folder_id.clone();
    let job_id_for_task = job_id.clone();
    let export_task = tokio::spawn(async move {
        core_for_task
            .export_folder_mbox_streaming(&folder_id_for_task, Some(&job_id_for_task), |_| async {
                Ok(())
            })
            .await
    });

    tokio::time::timeout(std::time::Duration::from_secs(5), fetch_started.notified())
        .await
        .expect("export should start IMAP fetch");
    assert!(core.cancel_folder_transfer(&job_id).unwrap());

    let cancelled = tokio::time::timeout(std::time::Duration::from_secs(5), export_task)
        .await
        .expect("cancelled export must return promptly")
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.status, FolderExportStatus::Cancelled);

    // Without releasing `release_hung`, a subsequent fetch for the second message
    // must acquire the per-account semaphore immediately and succeed.
    let next_outcome = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        core.body_manager().fetch_full_outcome(ids[1].clone()),
    )
    .await
    .expect("aborted flight must release account semaphore immediately")
    .unwrap();
    assert_eq!(next_outcome, FullBodyFetchOutcome::Ready);

    // First message's body state should have been reset so it can be retried later.
    let state0: String = db
        .query_row(
            "SELECT body_state FROM messages WHERE id = ?1",
            [&ids[0]],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state0, "missing");

    release_hung.notify_waiters();
}

#[test]
fn registry_rejects_duplicate_active_job_id() {
    let registry = FolderTransferRegistry::default();
    let job_id = uuid::Uuid::new_v4().to_string();
    let (_rx, guard) = registry.register(job_id.clone()).unwrap();
    let err = match registry.register(job_id.clone()) {
        Ok(_) => panic!("duplicate active job_id must fail"),
        Err(err) => err,
    };
    assert_eq!(err.code, ErrorCode::Conflict);
    drop(guard);
    assert!(registry.register(job_id).is_ok());
}

fn insert_trash(db: &Connection, folder: &str) {
    db.execute("INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at,origin)
      SELECT ?2,account_id,mailbox_source_id,'Trash','Trash','trash',1,'[]',0,0,synced_at,'remote' FROM folders WHERE id=?1",
      params![folder,uuid::Uuid::new_v4().to_string()]).unwrap();
}

#[tokio::test]
async fn save_then_delete_rechecks_the_whole_set_and_reports_queue_failure() {
    let one = b"From: a@example.test\r\nSubject: One\r\n\r\nOne\r\n";
    let two = b"From: b@example.test\r\nSubject: Two\r\n\r\nTwo\r\n";
    for fault in ["none", "position", "trash", "queue", "copy", "last"] {
        let (_dir, core, ids, folder, db, _events) = fixture_with_events(&[one, two]);
        insert_trash(&db, &folder);
        let target = core
            .accounts()
            .unwrap()
            .create_backup_local_folder("Saved")
            .unwrap();
        let before = format!(
            "CREATE TRIGGER fault AFTER INSERT ON message_bodies WHEN (SELECT COUNT(*) FROM messages WHERE folder_id='{}')=2 BEGIN ",
            target.id
        );
        let fault_sql = match fault {
            "position" => format!("{before} INSERT INTO message_versions(message_id,position_version) VALUES('{}',1) ON CONFLICT(message_id) DO UPDATE SET position_version=position_version+1; END;",ids[0]),
            "trash" => format!("{before} UPDATE folders SET role='trash' WHERE id='{folder}'; END;"),
            "copy" => format!("{before} UPDATE message_bodies SET is_partial=1 WHERE message_id=NEW.message_id; END;"),
            "last" => format!("{before} SELECT RAISE(ABORT,'last copy'); END;"),
            "queue" => "CREATE TRIGGER fault BEFORE INSERT ON message_deletions BEGIN SELECT RAISE(ABORT,'queue'); END;".to_owned(),
            _ => String::new(),
        };
        db.execute_batch(&fault_sql).unwrap();
        let saved = core.save_emails_to_local(&ids, &target.id, true).await;
        let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, u32>(0)).unwrap();
        assert_eq!(
            count("SELECT COUNT(*) FROM message_deletions"),
            if fault == "none" { 2 } else { 0 },
            "{fault}: {saved:?}"
        );
        let copies = count("SELECT COUNT(*) FROM messages WHERE sync_link_state='local_only'");
        if fault == "last" || fault == "copy" {
            assert!(saved.is_err(), "{fault}: {saved:?}");
            assert_eq!(copies, 0);
            continue;
        }
        assert_eq!(copies, 2);
        let result = saved.unwrap();
        assert_eq!(result.copied_ids.len(), 2);
        assert_eq!(result.deletion.is_some(), fault == "none");
        if fault != "none" {
            assert_eq!(
                serde_json::to_value(&result).unwrap()["deletionFailed"],
                true
            );
        }
        assert_eq!(
            core.export_local_message(&result.copied_ids[0]).unwrap().1,
            one
        );
        assert_eq!(
            core.export_local_message(&result.copied_ids[1]).unwrap().1,
            two
        );
        if let Some(deletion) = result.deletion {
            core.undo_delete(&deletion.batch_id).unwrap();
        }
    }
}

#[tokio::test]
async fn cached_stream_skips_a_changed_position_even_if_the_bytes_still_match() {
    let raw = b"From: a@example.test\r\nSubject: Contract\r\n\r\nOne\r\n";
    let (_dir, core, ids, folder, db, _events) = fixture_with_events(&[raw, raw]);
    let plan = core.prepare_folder_export(&folder).unwrap();
    db.execute(
        "INSERT INTO message_versions(message_id,position_version) VALUES(?1,1) ON CONFLICT(message_id) DO UPDATE SET position_version=position_version+1",
        [&ids[1]],
    )
    .unwrap();
    let mut chunks = vec![];
    core.stream_folder_export(plan, |raw| {
        chunks.push(raw);
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
    assert_eq!(chunks.len(), 1);
}

#[tokio::test]
async fn cancellation_rolls_back_only_the_active_batch_and_never_queues_deletion() {
    let raw = b"From: a@example.test\r\nSubject: Contract\r\n\r\nOne\r\n";
    let (_dir, core, ids, folder, db, _events) = fixture_with_events(&[raw]);
    insert_trash(&db, &folder);
    let mut service = core.accounts().unwrap();
    let target = service.create_backup_local_folder("Saved").unwrap();
    let id = service.body_identity(&ids[0]).unwrap();
    let sources = [service.storage().prepare_local_source(id).unwrap()];
    let store = service.storage_mut();
    let copied = store
        .commit_local_copies(&target.id, &sources, true, || false)
        .unwrap();
    let calls = std::cell::Cell::new(0);
    let skipped = store
        .commit_local_copies(&target.id, &sources, true, || {
            calls.set(calls.get() + 1);
            calls.get() == 2
        })
        .unwrap();
    assert!(skipped.ids.is_empty());
    assert_eq!(calls.get(), 2);
    let result = store.schedule_checked_deletion(
        &ids,
        false,
        false,
        false,
        (chrono::Utc::now(), chrono::Duration::seconds(5)),
        Some(crate::storage::local::SavedCopies {
            target: &target.id,
            sources: &sources,
            copies: &copied.ids,
            cancelled: &|| true,
        }),
    );
    assert_eq!(result.unwrap_err().code, ErrorCode::Conflict);
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM message_deletions", [], |r| r
            .get::<_, u32>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT total_count FROM folders WHERE id=?1",
            [&target.id],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
    drop(service);
    assert_eq!(core.export_local_message(&copied.ids[0]).unwrap().1, raw);
}

#[tokio::test]
async fn file_sync_failure_never_commits_a_copy_or_requests_deletion() {
    let raw = b"From: a@example.test\r\nSubject: Contract\r\n\r\nOne\r\n";
    let (_dir, core, ids, folder, db, _events) = fixture_with_events(&[raw]);
    insert_trash(&db, &folder);
    let target = core
        .accounts()
        .unwrap()
        .create_backup_local_folder("Saved")
        .unwrap();
    let files = core.accounts().unwrap().body_blobs();
    for step in ["cached_sync", "cached_dir"] {
        files.inject_failure(step);
        assert_eq!(
            core.save_emails_to_local(&ids, &target.id, true)
                .await
                .unwrap_err()
                .code,
            ErrorCode::StorageUnavailable
        );
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM message_deletions", [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM messages WHERE folder_id=?1",
                [&target.id],
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
            0
        );
    }
    assert_eq!(core.export_local_message(&ids[0]).unwrap().1, raw);
}
