use std::sync::Arc;

use rusqlite::Connection;
use tempfile::TempDir;
use tokio::sync::{mpsc, oneshot};

use super::*;
use crate::{
    mail::{BodyState, render},
    secrets::test_support::MemorySecrets,
    sync::bodies::tests::{create_account, seed, session},
};

const RAW: &[u8] = b"Subject: Your verification code\r\nContent-Type: text/plain\r\n\r\nYour verification code: 482913";

struct Fixture {
    _directory: TempDir,
    core: MailxCore,
    db: Connection,
    id: String,
    account: String,
    connections: mpsc::UnboundedReceiver<oneshot::Sender<Result<imap::Session, imap::ImapError>>>,
}

fn open_core() -> (TempDir, MailxCore) {
    let directory = TempDir::new().unwrap();
    let core = MailxCore::open(
        directory.path(),
        Arc::new(MemorySecrets::default()),
        tokio::runtime::Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    (directory, core)
}

fn mark_candidates(directory: &TempDir) -> Connection {
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.execute(
        "UPDATE messages SET subject = 'Your verification code', received_at = ?1",
        [Utc::now().to_rfc3339()],
    )
    .unwrap();
    db
}

fn fixture(cached: bool) -> Fixture {
    let (directory, core) = open_core();
    let (account, id) = {
        let mut service = core.accounts().unwrap();
        let account = create_account(&mut service, "notification");
        let (_, ids) = seed(&mut service, &account, &[Some(RAW.len() as u32)]);
        (account.id, ids[0].clone())
    };
    let db = mark_candidates(&directory);
    if cached {
        store_raw(&core, &id, RAW);
    }
    let (sender, connections) = mpsc::unbounded_channel();
    *core.notification_codes.connector.lock().unwrap() = Some(sender);
    Fixture {
        _directory: directory,
        core,
        db,
        id,
        account,
        connections,
    }
}

#[tokio::test]
async fn cached_notification_detection_has_no_network_or_state_effects() {
    let mut f = fixture(true);
    let before = f.core.get_email(&f.id).unwrap();
    let code = f
        .core
        .notification_verification_code(f.id.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(code.code, "482913");
    assert_eq!(f.core.get_email(&f.id).unwrap(), before);
    assert!(f.connections.try_recv().is_err());
}

async fn check_remote_mime(create_account: impl FnOnce(&mut AccountService) -> crate::Account) {
    use crate::sync::bodies::tests::{seed_folder, seed_messages};

    let (directory, core) = open_core();
    let ids = {
        let mut service = core.accounts().unwrap();
        let account = create_account(&mut service);
        let target = seed_folder(
            &mut service,
            &account,
            4,
            crate::mail::PROXY_GENERATION.get(),
        );
        let items =
            ["cold", "cached", "unknown-size", "known-large"].map(|id| (id.to_owned(), None));
        if account.connection.is_graph() {
            service.graph_assign(&target, &items).unwrap().unwrap();
        } else {
            service.ews_assign(&target, &items).unwrap().unwrap();
        }
        let size = Some(RAW.len() as u32);
        seed_messages(
            &mut service,
            &target,
            &[size, size, None, Some(MAX_EML_BYTES as u32 + 1)],
        )
    };
    drop(mark_candidates(&directory));
    store_raw(&core, &ids[1], RAW);
    let (connector, mut imap) = mpsc::unbounded_channel();
    *core.notification_codes.connector.lock().unwrap() = Some(connector);
    for (index, id) in ids.iter().enumerate() {
        let before = core.get_email(id).unwrap();
        let found = core
            .notification_verification_code(id.clone())
            .await
            .unwrap()
            .is_some();
        assert_eq!(found, index < 2, "synthetic MIME case {index}");
        let state = core.cached_verification_code_status(id).unwrap().state;
        if found {
            assert_eq!(state, VerificationCodeState::Ready);
            assert!(
                core.notification_verification_code(id.clone())
                    .await
                    .unwrap()
                    .is_some()
            );
        } else {
            // Oversized responses must be rejected before detection can cache a result.
            assert_eq!(state, VerificationCodeState::Unchecked);
        }
        assert!(core.get_email(id).unwrap() == before);
    }
    assert!(imap.try_recv().is_err());
}

#[tokio::test]
async fn graph_notification_reads_only_uncached_bounded_mime() {
    use crate::graph::tests::{MockReply, create_test_graph_account, spawn_mock_graph};

    let (base, requests) = spawn_mock_graph(|request, _| match request.path.as_str() {
        "/oauth/token" => MockReply::json(
            200,
            serde_json::json!({"access_token":"synthetic", "token_type":"Bearer", "expires_in":3600}),
        ),
        "/v1.0/me/messages/cold/$value" => MockReply::bytes(200, "message/rfc822", RAW.to_vec()),
        "/v1.0/me/messages/unknown-size/$value" => {
            MockReply::bytes(200, "message/rfc822", vec![b'x'; MAX_EML_BYTES + 1])
        }
        _ => MockReply::empty(404),
    })
    .await;
    check_remote_mime(|service| create_test_graph_account(service, &base)).await;
    let requests = requests.lock().unwrap();
    let reads: Vec<_> = requests
        .iter()
        .filter(|request| request.path != "/oauth/token")
        .map(|request| (request.method.as_str(), request.path.as_str()))
        .collect();
    assert_eq!(
        reads,
        [
            ("GET", "/v1.0/me/messages/cold/$value"),
            ("GET", "/v1.0/me/messages/unknown-size/$value"),
        ]
    );
}

#[tokio::test]
async fn ews_notification_reads_only_uncached_bounded_mime() {
    use crate::ews::tests::answer_mime;
    use serde_json::json;

    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let url = format!(
        "http://{}/EWS/Exchange.asmx",
        listener.local_addr().unwrap()
    );
    let receiver = async {
        answer_mime(&listener, "cold", RAW).await;
        answer_mime(&listener, "unknown-size", &vec![b'x'; MAX_EML_BYTES + 1]).await;
    };
    let check = check_remote_mime(|service| {
        let config = json!({
            "displayName":"Exchange", "emailAddress":"alice@example.test", "providerId":null,
            "backend":"ews", "ews":{"url":url,"username":"EXAMPLE\\alice"},
            "authentication":{"kind":"password","mode":"shared","password":{"action":"replace","value":"controlled-password"}},
            "route":{"kind":"direct"}
        });
        let request = json!({"requestId":Uuid::new_v4(), "config":config});
        service
            .create(serde_json::from_value(request).unwrap())
            .unwrap()
    });
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        tokio::join!(receiver, check)
    })
    .await
    .unwrap();
    assert_eq!(
        listener.into_std().unwrap().accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn automatic_copy_rechecks_recent_unread_inbox_eligibility_before_writing() {
    for update in [
        "UPDATE messages SET is_read = 1",
        "UPDATE messages SET received_at = '2000-01-01T00:00:00Z'",
        "UPDATE messages SET received_at = '2200-01-01T00:00:00Z'",
        "UPDATE messages SET remote_state = 'deleted'",
        "UPDATE folders SET role = 'sent'",
        "UPDATE accounts SET mailbox_source_id = 'different-source'",
    ] {
        let f = fixture(true);
        let status = recognize(&f).await;
        f.db.execute(update, []).unwrap();
        assert!(
            f.core
                .copy_new_verification_code(
                    &f.id,
                    status.recognition_id.as_deref().unwrap(),
                    |_| panic!("stale mail: {update}")
                )
                .is_err(),
            "{update}"
        );
    }
}

#[tokio::test]
async fn automatic_copy_keeps_mail_unread_and_never_queues_cleanup() {
    let f = fixture(true);
    add_trash(&f);
    let status = recognize(&f).await;
    let before = f.core.get_email(&f.id).unwrap();
    let result = f
        .core
        .copy_new_verification_code(&f.id, status.recognition_id.as_deref().unwrap(), |code| {
            assert_eq!(code, "482913");
            Ok(())
        })
        .unwrap();
    assert_eq!(result.cleanup, VerificationCodeCleanup::Disabled);
    assert!(result.deletion.is_none());
    assert_eq!(f.core.get_email(&f.id).unwrap(), before);
    assert!(
        f.core
            .copy_new_verification_code(&f.id, status.recognition_id.as_deref().unwrap(), |_| Err(
                internal()
            ))
            .is_err()
    );
    assert_eq!(f.core.get_email(&f.id).unwrap(), before);
}

#[tokio::test]
async fn only_current_unread_recent_inbox_candidates_are_fetched() {
    for update in [
        "UPDATE messages SET is_read = 1",
        "UPDATE messages SET received_at = '2000-01-01T00:00:00Z'",
        "UPDATE messages SET received_at = '2200-01-01T00:00:00Z'",
        "UPDATE messages SET subject = 'Monthly invoice'",
        "UPDATE messages SET remote_state = 'deleted'",
        "UPDATE folders SET role = 'sent'",
        "UPDATE accounts SET mailbox_source_id = 'different-source'",
        "UPDATE folder_sync_cursors SET uid_validity = 8; UPDATE messages SET remote_state = 'stale'",
        "UPDATE messages SET size = 1048577",
    ] {
        let mut f = fixture(false);
        f.db.execute_batch(update).unwrap();
        assert!(
            f.core
                .notification_verification_code(f.id.clone())
                .await
                .unwrap()
                .is_none(),
            "{update}"
        );
        assert!(f.connections.try_recv().is_err(), "{update}");
    }
}

#[tokio::test]
async fn click_revalidation_binds_account_and_allows_read_but_not_old_or_deleted_mail() {
    let f = fixture(true);
    assert!(
        f.core
            .notification_code_is_current(&f.account, &f.id)
            .unwrap()
    );
    assert!(
        !f.core
            .notification_code_is_current("different-account", &f.id)
            .unwrap()
    );
    f.db.execute("UPDATE messages SET is_read = 1", []).unwrap();
    assert!(
        f.core
            .notification_code_is_current(&f.account, &f.id)
            .unwrap()
    );
    f.db.execute("UPDATE messages SET remote_state = 'deleted'", [])
        .unwrap();
    assert!(
        !f.core
            .notification_code_is_current(&f.account, &f.id)
            .unwrap()
    );
}

#[tokio::test]
async fn network_uses_read_only_peek_and_keeps_body_missing() {
    let mut f = fixture(false);
    let core = f.core.clone();
    let id = f.id.clone();
    let task = tokio::spawn(async move { core.notification_verification_code(id).await });
    let requested = f.connections.recv().await.unwrap();
    let (connection, release, server) = session(1, 7, RAW).await;
    requested.send(Ok(connection)).ok().unwrap();
    release.send(()).unwrap();
    assert_eq!(task.await.unwrap().unwrap().unwrap().code, "482913");
    server.await.unwrap();
    let detail = f.core.get_email(&f.id).unwrap();
    assert_eq!(detail.summary.body_state, BodyState::Missing);
    assert!(!detail.summary.is_read);
    let rows: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_bodies", [], |row| row.get(0))
            .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn delayed_network_result_cannot_survive_account_revision_change() {
    let mut f = fixture(false);
    let core = f.core.clone();
    let id = f.id.clone();
    let task = tokio::spawn(async move { core.notification_verification_code(id).await });
    let requested = f.connections.recv().await.unwrap();
    let (connection, release, server) = session(1, 7, RAW).await;
    requested.send(Ok(connection)).ok().unwrap();
    f.db.execute("UPDATE accounts SET revision = revision + 1", [])
        .unwrap();
    release.send(()).unwrap();
    assert!(task.await.unwrap().unwrap().is_none());
    server.await.unwrap();
}

#[tokio::test]
async fn uidvalidity_mismatch_falls_back_without_fetching() {
    let mut f = fixture(false);
    let core = f.core.clone();
    let id = f.id.clone();
    let task = tokio::spawn(async move { core.notification_verification_code(id).await });
    let requested = f.connections.recv().await.unwrap();
    let (connection, _release, server) = session(1, 8, RAW).await;
    requested.send(Ok(connection)).ok().unwrap();
    assert!(task.await.unwrap().unwrap().is_none());
    server.await.unwrap();
}

#[tokio::test]
async fn cancelling_a_caller_drops_its_pending_connection_and_releases_the_gate() {
    let mut f = fixture(false);
    let core = f.core.clone();
    let id = f.id.clone();
    let task = tokio::spawn(async move { core.notification_verification_code(id).await });
    let requested = f.connections.recv().await.unwrap();
    assert_eq!(f.core.notification_codes.gate.available_permits(), 1);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(requested.is_closed());
    assert_eq!(f.core.notification_codes.gate.available_permits(), 2);
    assert_eq!(
        f.core.get_email(&f.id).unwrap().summary.body_state,
        BodyState::Missing
    );
}

#[tokio::test]
async fn global_gate_limits_parallel_requests_and_timeout_discards_waiting_work() {
    let mut f = fixture(false);
    let ids = {
        let mut service = f.core.accounts().unwrap();
        let account = service.get(&f.account).unwrap();
        seed(&mut service, &account, &[Some(RAW.len() as u32); 3]).1
    };
    f.db.execute(
        "UPDATE messages SET subject = 'Your verification code', received_at = ?1",
        [Utc::now().to_rfc3339()],
    )
    .unwrap();
    let mut jobs = Vec::new();
    for id in ids {
        let core = f.core.clone();
        jobs.push(tokio::spawn(async move {
            core.notification_verification_code(id).await
        }));
    }
    let first = f.connections.recv().await.unwrap();
    let second = f.connections.recv().await.unwrap();
    assert!(f.connections.try_recv().is_err());
    for task in jobs {
        assert!(task.await.unwrap().unwrap().is_none());
    }
    assert!(first.is_closed() && second.is_closed());
    assert_eq!(f.core.notification_codes.gate.available_permits(), 2);
}

fn cache_raw(f: &Fixture, raw: &[u8]) {
    store_raw(&f.core, &f.id, raw);
}

fn store_raw(core: &MailxCore, id: &str, raw: &[u8]) {
    let (identity, blobs) = {
        let service = core.accounts().unwrap();
        (service.body_identity(id).unwrap(), service.body_blobs())
    };
    let blob = blobs.put(raw).unwrap();
    let rendered = render::render(raw, id).unwrap();
    let mut service = core.accounts().unwrap();
    if !service.body_begin(&identity).unwrap() {
        assert!(service.body_rebuild(&identity).unwrap());
    }
    assert!(service.body_commit(&identity, &blob, &rendered).unwrap());
}

fn add_trash(f: &Fixture) {
    use crate::{mail::FolderRole, sync::folders::FolderRecord};
    let mut service = f.core.accounts().unwrap();
    let account = service.get(&f.account).unwrap();
    let folders =
        [("INBOX", FolderRole::Inbox), ("Trash", FolderRole::Trash)].map(|(name, role)| {
            FolderRecord {
                remote_name: name.into(),
                parent_remote_name: None,
                name: name.into(),
                delimiter: Some("/".into()),
                role,
                selectable: true,
                attributes: vec![],
                status: None,
            }
        });
    service
        .store_folders(&account.id, &account.mailbox_source_id, &folders)
        .unwrap();
}

async fn recognize(f: &Fixture) -> VerificationCodeStatus {
    let status = f
        .core
        .verification_code_status(f.id.clone(), false)
        .await
        .unwrap();
    assert_eq!(status.state, VerificationCodeState::Ready);
    assert_eq!(status.code.as_deref(), Some("482913"));
    assert!(
        status
            .recognition_id
            .as_deref()
            .is_some_and(|id| Uuid::parse_str(id).is_ok())
    );
    status
}

#[tokio::test]
async fn ui_status_and_copy_work_for_read_old_archived_mail_with_any_cached_subject() {
    let mut f = fixture(true);
    f.db.execute("UPDATE messages SET is_read = 1, received_at = '2000-01-01T00:00:00Z', subject = 'Account details'", []).unwrap();
    f.db.execute("UPDATE folders SET role = 'archive'", [])
        .unwrap();
    cache_raw(
        &f,
        b"Subject: Account details\r\nContent-Type: text/plain\r\n\r\nVerification code: 482913",
    );
    assert!(
        f.core
            .notification_verification_code(f.id.clone())
            .await
            .unwrap()
            .is_none()
    );
    let status = recognize(&f).await;
    let mut copied = String::new();
    let result = f
        .core
        .copy_verification_code(
            &f.id,
            status.recognition_id.as_deref().unwrap(),
            false,
            |code| {
                copied = code.to_owned();
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(copied, "482913");
    assert_eq!(result.cleanup, VerificationCodeCleanup::Disabled);
    assert!(result.deletion.is_none());
    assert!(f.core.get_email(&f.id).unwrap().summary.is_read);
    assert!(f.connections.try_recv().is_err());
}

#[tokio::test]
async fn ui_does_not_download_uncached_ordinary_mail_or_without_permission() {
    let mut f = fixture(false);
    let status = f
        .core
        .verification_code_status(f.id.clone(), false)
        .await
        .unwrap();
    assert_eq!(status.state, VerificationCodeState::Unchecked);
    f.db.execute("UPDATE messages SET subject = 'Weekly report'", [])
        .unwrap();
    let status = f
        .core
        .verification_code_status(f.id.clone(), true)
        .await
        .unwrap();
    assert_eq!(status.state, VerificationCodeState::Unchecked);
    assert!(f.connections.try_recv().is_err());
    cache_raw(&f, RAW);
    recognize(&f).await;
}

#[tokio::test]
async fn recognized_mail_is_available_even_when_both_network_slots_are_busy() {
    let f = fixture(true);
    let expected = recognize(&f).await;
    let _busy = f
        .core
        .notification_codes
        .gate
        .acquire_many(2)
        .await
        .unwrap();
    let status = tokio::time::timeout(
        Duration::from_secs(1),
        f.core.verification_code_status(f.id.clone(), false),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(status, expected);
}

#[tokio::test]
async fn notification_and_ui_share_a_result_and_concurrent_reads_share_one_download() {
    let mut f = fixture(false);
    let mut jobs = Vec::new();
    for _ in 0..3 {
        let core = f.core.clone();
        let id = f.id.clone();
        jobs.push(tokio::spawn(async move {
            core.verification_code_status(id, true).await.unwrap()
        }));
    }
    let requested = f.connections.recv().await.unwrap();
    tokio::task::yield_now().await;
    assert!(f.connections.try_recv().is_err());
    let (connection, release, server) = session(1, 7, RAW).await;
    requested.send(Ok(connection)).ok().unwrap();
    release.send(()).unwrap();
    let mut statuses = Vec::new();
    for job in jobs {
        statuses.push(job.await.unwrap());
    }
    assert!(statuses.iter().all(|status| status == &statuses[0]));
    assert_eq!(statuses[0].state, VerificationCodeState::Ready);
    assert_eq!(
        f.core
            .notification_verification_code(f.id.clone())
            .await
            .unwrap()
            .unwrap()
            .code,
        "482913"
    );
    assert_eq!(
        f.core.cached_verification_code_status(&f.id).unwrap(),
        statuses[0]
    );
    assert!(f.connections.try_recv().is_err());
    server.await.unwrap();
    // A later normal reader download of exactly the same MIME keeps the token.
    cache_raw(&f, RAW);
    assert_eq!(
        f.core.cached_verification_code_status(&f.id).unwrap(),
        statuses[0]
    );
}

#[tokio::test]
async fn body_version_changes_invalidate_old_capabilities_and_recognize_again() {
    let f = fixture(true);
    let status = recognize(&f).await;
    cache_raw(
        &f,
        b"Subject: Account details\r\nContent-Type: text/plain\r\n\r\nVerification code: 762951",
    );
    let result = f.core.copy_verification_code(
        &f.id,
        status.recognition_id.as_deref().unwrap(),
        true,
        |_| panic!("stale code must not copy"),
    );
    assert_eq!(result.unwrap_err().code, ErrorCode::Conflict);
    assert_eq!(
        f.core.cached_verification_code_status(&f.id).unwrap().state,
        VerificationCodeState::Unchecked
    );
    let next = f
        .core
        .verification_code_status(f.id.clone(), false)
        .await
        .unwrap();
    assert_eq!(next.code.as_deref(), Some("762951"));
    assert_ne!(next.recognition_id, status.recognition_id);
}

#[tokio::test]
async fn stale_identity_unknown_capability_and_deleted_mail_never_invoke_clipboard() {
    for update in [
        "UPDATE accounts SET revision = revision + 1",
        "UPDATE accounts SET mailbox_source_id = 'changed-source'",
        "UPDATE folder_sync_cursors SET uid_validity = 8; UPDATE messages SET remote_state = 'stale'",
        "UPDATE messages SET remote_state = 'deleted'",
    ] {
        let f = fixture(true);
        let status = recognize(&f).await;
        f.db.execute_batch(update).unwrap();
        assert!(
            f.core
                .copy_verification_code(
                    &f.id,
                    status.recognition_id.as_deref().unwrap(),
                    false,
                    |_| panic!("stale code must not copy")
                )
                .is_err(),
            "{update}"
        );
    }
    let f = fixture(true);
    recognize(&f).await;
    assert_eq!(
        f.core
            .copy_verification_code(&f.id, &Uuid::new_v4().to_string(), false, |_| panic!(
                "unknown capability"
            ))
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
}

#[tokio::test]
async fn clipboard_failure_never_queues_cleanup_and_a_later_retry_can_succeed() {
    let f = fixture(true);
    add_trash(&f);
    let status = recognize(&f).await;
    let error = f
        .core
        .copy_verification_code(
            &f.id,
            status.recognition_id.as_deref().unwrap(),
            true,
            |_| Err(internal()),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(f.core.get_email(&f.id).is_ok());
    let count: u32 =
        f.db.query_row("SELECT COUNT(*) FROM message_deletions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
    let result = f
        .core
        .copy_verification_code(
            &f.id,
            status.recognition_id.as_deref().unwrap(),
            true,
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(result.cleanup, VerificationCodeCleanup::Queued);
}

#[tokio::test]
async fn copy_policy_is_sampled_after_waiting_for_service_admission() {
    use std::sync::atomic::{AtomicBool, Ordering};

    for latest in [false, true] {
        let f = fixture(true);
        add_trash(&f);
        let status = recognize(&f).await;
        let preference = Arc::new(AtomicBool::new(!latest));
        let copied = Arc::new(AtomicBool::new(false));
        let held = f.core.accounts().unwrap();
        let (started, queued) = std::sync::mpsc::channel();
        let core = f.core.clone();
        let id = f.id.clone();
        let policy = preference.clone();
        let writes = copied.clone();
        let operation = std::thread::spawn(move || {
            started.send(()).unwrap();
            core.copy_verification_code_with_policy(
                &id,
                status.recognition_id.as_deref().unwrap(),
                |code| {
                    assert_eq!(code, "482913");
                    writes.store(true, Ordering::SeqCst);
                    let enabled = policy.load(Ordering::SeqCst);
                    Ok(VerificationCodeCopyPolicy {
                        mark_read_after_copy: enabled,
                        trash_after_copy: enabled,
                    })
                },
            )
        });
        queued.recv().unwrap();
        assert!(!copied.load(Ordering::SeqCst));
        preference.store(latest, Ordering::SeqCst);
        drop(held);
        let result = operation.join().unwrap().unwrap();
        assert!(copied.load(Ordering::SeqCst));
        assert_eq!(result.marked_read, latest);
        assert_eq!(
            result.cleanup,
            if latest {
                VerificationCodeCleanup::Queued
            } else {
                VerificationCodeCleanup::Disabled
            }
        );
    }
}

#[tokio::test]
async fn successful_copy_moves_only_one_mail_to_trash_with_undo_and_no_duplicate_deletion() {
    let f = fixture(true);
    add_trash(&f);
    let status = recognize(&f).await;
    let before = Utc::now();
    let mut count = 0;
    let result = f
        .core
        .copy_verification_code(
            &f.id,
            status.recognition_id.as_deref().unwrap(),
            true,
            |code| {
                assert_eq!(code, "482913");
                count += 1;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(result.cleanup, VerificationCodeCleanup::Queued);
    assert_eq!(result.email_id, f.id);
    assert_eq!(result.account_id, f.account);
    let deletion = result.deletion.unwrap();
    assert!(!deletion.permanent);
    assert!(
        DateTime::parse_from_rfc3339(&deletion.undo_until).unwrap()
            >= before + chrono::Duration::seconds(4)
    );
    assert!(f.core.get_email(&f.id).is_err());
    assert!(
        f.core
            .copy_verification_code(
                &f.id,
                status.recognition_id.as_deref().unwrap(),
                true,
                |_| {
                    count += 1;
                    Ok(())
                }
            )
            .is_err()
    );
    assert_eq!(count, 1);
    let queued: u32 =
        f.db.query_row("SELECT COUNT(*) FROM message_deletions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(queued, 1);
    f.core.undo_delete(&deletion.batch_id).unwrap();
    assert!(f.core.get_email(&f.id).is_ok());
}

#[tokio::test]
async fn no_trash_or_already_trashed_mail_only_copies_and_never_expunges() {
    for in_trash in [false, true] {
        let f = fixture(true);
        if in_trash {
            f.db.execute("UPDATE folders SET role = 'trash'", [])
                .unwrap();
        }
        let status = recognize(&f).await;
        let mut copied = false;
        let result = f
            .core
            .copy_verification_code(
                &f.id,
                status.recognition_id.as_deref().unwrap(),
                true,
                |_| {
                    copied = true;
                    Ok(())
                },
            )
            .unwrap();
        assert!(copied);
        assert_eq!(result.cleanup, VerificationCodeCleanup::Unavailable);
        assert!(result.deletion.is_none());
        assert!(f.core.get_email(&f.id).is_ok());
        let queued: u32 =
            f.db.query_row("SELECT COUNT(*) FROM message_deletions", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(queued, 0);
    }
}

#[tokio::test]
async fn scheduling_failure_is_reported_after_successful_copy_without_losing_mail() {
    let f = fixture(true);
    add_trash(&f);
    let status = recognize(&f).await;
    f.db.execute_batch("CREATE TRIGGER reject_cleanup BEFORE INSERT ON message_deletions BEGIN SELECT RAISE(FAIL, 'synthetic'); END;").unwrap();
    let mut copied = false;
    let result = f
        .core
        .copy_verification_code(
            &f.id,
            status.recognition_id.as_deref().unwrap(),
            true,
            |_| {
                copied = true;
                Ok(())
            },
        )
        .unwrap();
    assert!(copied);
    assert_eq!(result.cleanup, VerificationCodeCleanup::Failed);
    assert!(result.deletion.is_none());
    assert!(f.core.get_email(&f.id).is_ok());
}

#[tokio::test]
async fn mark_read_after_copy_marks_unread_queues_seen_emits_event_and_is_idempotent() {
    let directory = TempDir::new().unwrap();
    let events = Arc::new(std::sync::Mutex::new(Vec::<crate::MailStateChanged>::new()));
    let sink = events.clone();
    let core = MailxCore::open(
        directory.path(),
        Arc::new(MemorySecrets::default()),
        tokio::runtime::Handle::current(),
        Arc::new(move |event: &crate::CoreEvent| {
            if let crate::CoreEvent::MailStateChanged(change) = event {
                sink.lock().unwrap().push(change.clone());
            }
        }),
    )
    .unwrap();
    let id = {
        let mut service = core.accounts().unwrap();
        let account = create_account(&mut service, "mark-read");
        let (_, ids) = seed(&mut service, &account, &[Some(RAW.len() as u32)]);
        ids[0].clone()
    };
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.execute(
        "UPDATE folders SET unread_count = 3, synced_at = '2026-01-01T00:00:00Z' WHERE role = 'inbox'",
        [],
    )
    .unwrap();
    db.execute(
        "UPDATE messages SET subject = 'Your verification code', received_at = ?1, is_read = 0",
        [Utc::now().to_rfc3339()],
    )
    .unwrap();
    {
        let (identity, blobs) = {
            let service = core.accounts().unwrap();
            (service.body_identity(&id).unwrap(), service.body_blobs())
        };
        let blob = blobs.put(RAW).unwrap();
        let rendered = render::render(RAW, &id).unwrap();
        let mut service = core.accounts().unwrap();
        assert!(service.body_begin(&identity).unwrap());
        assert!(service.body_commit(&identity, &blob, &rendered).unwrap());
    }
    let status = core
        .verification_code_status(id.clone(), false)
        .await
        .unwrap();
    let recognition_id = status.recognition_id.as_deref().unwrap();
    events.lock().unwrap().clear();

    // Clipboard failure leaves the message unread and does not emit mail state events.
    assert!(
        core.copy_verification_code_with_options(
            &id,
            recognition_id,
            VerificationCodeCopyPolicy {
                mark_read_after_copy: true,
                trash_after_copy: false,
            },
            |_| Err(AppError::new(ErrorCode::Internal)),
        )
        .is_err()
    );
    let is_read: bool = db
        .query_row("SELECT is_read FROM messages WHERE id = ?1", [&id], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(!is_read);
    assert!(events.lock().unwrap().is_empty());

    // First successful copy marks the unread email read, decrements unread_count once,
    // queues \Seen writeback, and emits MailStateChanged(Flags).
    let first = core
        .copy_verification_code_with_options(
            &id,
            recognition_id,
            VerificationCodeCopyPolicy {
                mark_read_after_copy: true,
                trash_after_copy: false,
            },
            |code| {
                assert_eq!(code, "482913");
                Ok(())
            },
        )
        .unwrap();
    assert!(first.marked_read);
    assert_eq!(first.cleanup, VerificationCodeCleanup::Disabled);
    let is_read: bool = db
        .query_row("SELECT is_read FROM messages WHERE id = ?1", [&id], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(is_read);
    let unread: i64 = db
        .query_row(
            "SELECT unread_count FROM folders WHERE role = 'inbox'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unread, 2);
    let seen_queued: u32 = db
        .query_row(
            "SELECT COUNT(*) FROM flag_changes WHERE message_id = ?1 AND flag = 'seen' AND wanted = 1",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(seen_queued, 1);
    {
        let recorded = events.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].kind, crate::events::MailStateChangeKind::Flags);
        assert_eq!(recorded[0].email_ids, vec![id.clone()]);
    }

    // Second copy on the now-read email succeeds with marked_read == false and no extra decrement.
    let second = core
        .copy_verification_code_with_options(
            &id,
            recognition_id,
            VerificationCodeCopyPolicy {
                mark_read_after_copy: true,
                trash_after_copy: false,
            },
            |_| Ok(()),
        )
        .unwrap();
    assert!(!second.marked_read);
    let unread: i64 = db
        .query_row(
            "SELECT unread_count FROM folders WHERE role = 'inbox'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unread, 2);
    assert_eq!(events.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn mark_read_and_trash_together_decrements_unread_once_and_keeps_read_on_undo_or_unavailable()
{
    // Case 1: Both mark_read and trash succeed, then undo keeps email read without inflating unread.
    let f = fixture(true);
    add_trash(&f);
    f.db.execute(
        "UPDATE folders SET unread_count = 3, synced_at = '2026-01-01T00:00:00Z' WHERE role = 'inbox'",
        [],
    )
    .unwrap();
    f.db.execute("UPDATE messages SET is_read = 0 WHERE id = ?1", [&f.id])
        .unwrap();
    let status = recognize(&f).await;
    let result = f
        .core
        .copy_verification_code_with_options(
            &f.id,
            status.recognition_id.as_deref().unwrap(),
            VerificationCodeCopyPolicy {
                mark_read_after_copy: true,
                trash_after_copy: true,
            },
            |_| Ok(()),
        )
        .unwrap();
    assert!(result.marked_read);
    assert_eq!(result.cleanup, VerificationCodeCleanup::Queued);
    let deletion = result.deletion.unwrap();
    let unread: i64 =
        f.db.query_row(
            "SELECT unread_count FROM folders WHERE role = 'inbox'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unread, 2);
    f.core.undo_delete(&deletion.batch_id).unwrap();
    let unread_after_undo: i64 =
        f.db.query_row(
            "SELECT unread_count FROM folders WHERE role = 'inbox'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unread_after_undo, 2);
    let is_read: bool =
        f.db.query_row("SELECT is_read FROM messages WHERE id = ?1", [&f.id], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(is_read);

    // Case 2: Trash is unavailable -> email stays in Inbox but is still marked read.
    let f2 = fixture(true);
    f2.db
        .execute("UPDATE messages SET is_read = 0 WHERE id = ?1", [&f2.id])
        .unwrap();
    let status2 = recognize(&f2).await;
    let result2 = f2
        .core
        .copy_verification_code_with_options(
            &f2.id,
            status2.recognition_id.as_deref().unwrap(),
            VerificationCodeCopyPolicy {
                mark_read_after_copy: true,
                trash_after_copy: true,
            },
            |_| Ok(()),
        )
        .unwrap();
    assert!(result2.marked_read);
    assert_eq!(result2.cleanup, VerificationCodeCleanup::Unavailable);
    let is_read2: bool = f2
        .db
        .query_row(
            "SELECT is_read FROM messages WHERE id = ?1",
            [&f2.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(is_read2);

    // Case 3: Automatic new-mail copy never marks read.
    let f3 = fixture(true);
    f3.db
        .execute("UPDATE messages SET is_read = 0 WHERE id = ?1", [&f3.id])
        .unwrap();
    let status3 = recognize(&f3).await;
    let result3 = f3
        .core
        .copy_new_verification_code(&f3.id, status3.recognition_id.as_deref().unwrap(), |_| {
            Ok(())
        })
        .unwrap();
    assert!(!result3.marked_read);
    assert_eq!(result3.cleanup, VerificationCodeCleanup::Disabled);
    let is_read3: bool = f3
        .db
        .query_row(
            "SELECT is_read FROM messages WHERE id = ?1",
            [&f3.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!is_read3);
}

#[tokio::test]
async fn negative_and_ambiguous_results_are_shared_without_exposing_candidates() {
    let f = fixture(true);
    for (raw, expected) in [
        (b"Subject: Report\r\nContent-Type: text/plain\r\n\r\nNothing to verify".as_slice(), VerificationCodeState::NotFound),
        (b"Subject: Verification code\r\nContent-Type: text/plain\r\n\r\nVerification code: 482913 or 762951".as_slice(), VerificationCodeState::Ambiguous),
    ] {
        cache_raw(&f, raw);
        let status = f.core.verification_code_status(f.id.clone(), false).await.unwrap();
        assert_eq!(status.state, expected);
        assert!(status.code.is_none() && status.recognition_id.is_none());
        assert_eq!(f.core.cached_verification_code_status(&f.id).unwrap(), status);
    }
    cache_raw(&f, RAW);
    let ready = recognize(&f).await;
    assert!(!format!("{ready:?}").contains("482913"));
    assert!(!format!("{ready:?}").contains(ready.recognition_id.as_deref().unwrap()));
    assert!(serde_json::to_string(&ready).unwrap().contains("482913"));
}

#[tokio::test]
async fn notification_and_auto_copy_tolerate_small_future_clock_skew_but_reject_far_future() {
    let f = fixture(true);
    let skewed = (Utc::now() + chrono::Duration::seconds(45)).to_rfc3339();
    f.db.execute("UPDATE messages SET received_at = ?1", [&skewed])
        .unwrap();
    let code = f
        .core
        .notification_verification_code(f.id.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(code.code, "482913");
    let status = f.core.cached_verification_code_status(&f.id).unwrap();
    let outcome = f
        .core
        .copy_new_verification_code(&f.id, status.recognition_id.as_deref().unwrap(), |c| {
            assert_eq!(c, "482913");
            Ok(())
        })
        .unwrap();
    assert_eq!(outcome.email_id, f.id);

    let far_future = (Utc::now() + chrono::Duration::minutes(5)).to_rfc3339();
    f.db.execute("UPDATE messages SET received_at = ?1", [&far_future])
        .unwrap();
    assert!(
        f.core
            .notification_verification_code(f.id.clone())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        f.core
            .copy_new_verification_code(&f.id, status.recognition_id.as_deref().unwrap(), |_| {
                panic!("far future message must not be copied")
            })
            .is_err()
    );
}

#[tokio::test]
async fn prepare_inbox_arrivals_delivers_category_and_rule_muted_mail_without_notifying_and_excludes_blocked()
 {
    let f = fixture(true);
    let now_str = Utc::now().to_rfc3339();
    let (muted_id, rule_muted_id, blocked_id) = {
        let mut service = f.core.accounts().unwrap();
        let account = service.get(&f.account).unwrap();
        let (_, ids) = seed(&mut service, &account, &[Some(64), Some(64), Some(64)]);
        (ids[0].clone(), ids[1].clone(), ids[2].clone())
    };
    f.db.execute(
        "UPDATE messages SET subject = 'Your verification code', from_address = 'auth@example.test', received_at = ?1, detected_category = 'notifications' WHERE id = ?2",
        rusqlite::params![&now_str, &muted_id],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET subject = 'Login code', from_address = 'login@example.test', received_at = ?1, detected_category = 'personal' WHERE id = ?2",
        rusqlite::params![&now_str, &rule_muted_id],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET subject = 'Security code', from_address = 'blocked@example.test', received_at = ?1, detected_category = 'personal' WHERE id = ?2",
        rusqlite::params![&now_str, &blocked_id],
    )
    .unwrap();
    f.db.execute(
        "UPDATE mail_categories SET mute_notifications = 1 WHERE id = 'notifications'",
        [],
    )
    .unwrap();
    {
        let mut service = f.core.accounts().unwrap();
        service
            .set_sender_rule(
                "blocked@example.test",
                crate::SenderRuleState {
                    is_blocked: true,
                    ..Default::default()
                },
            )
            .unwrap();
    }

    let arrivals = vec![
        crate::events::NewMailMessage {
            email_id: muted_id.clone(),
            from: crate::MailAddress {
                name: None,
                address: "auth@example.test".into(),
            },
            subject: "Your verification code".into(),
            received_at: now_str.clone(),
            is_priority: false,
            in_main_list: false,
        },
        crate::events::NewMailMessage {
            email_id: rule_muted_id.clone(),
            from: crate::MailAddress {
                name: None,
                address: "login@example.test".into(),
            },
            subject: "Login code".into(),
            received_at: now_str.clone(),
            is_priority: false,
            in_main_list: true,
        },
        crate::events::NewMailMessage {
            email_id: blocked_id.clone(),
            from: crate::MailAddress {
                name: None,
                address: "blocked@example.test".into(),
            },
            subject: "Security code".into(),
            received_at: now_str,
            is_priority: false,
            in_main_list: true,
        },
    ];
    let mut checks = crate::events::NotificationChecks::default();
    checks.suppressed.insert(rule_muted_id.clone());
    let service = f.core.accounts().unwrap();
    let (inbox_mail, notification_mail) = service
        .prepare_inbox_arrivals(&f.account, "Test".into(), arrivals, &mut checks)
        .unwrap();
    assert!(notification_mail.is_none());
    let inbox_mail = inbox_mail.expect("non-blocked muted arrivals must reach inbox automation");
    let ids: Vec<&str> = inbox_mail
        .messages
        .iter()
        .map(|m| m.email_id.as_str())
        .collect();
    assert_eq!(ids, vec![muted_id.as_str(), rule_muted_id.as_str()]);
}

#[tokio::test]
async fn archived_and_moving_inbox_mail_is_excluded_from_auto_copy_and_inbox_arrivals() {
    let f = fixture(false);
    let now_str = Utc::now().to_rfc3339();
    let (archived_id, moving_id, folder_id, source_id) = {
        let mut service = f.core.accounts().unwrap();
        let account = service.get(&f.account).unwrap();
        let (target, ids) = seed(
            &mut service,
            &account,
            &[Some(RAW.len() as u32), Some(RAW.len() as u32)],
        );
        (
            ids[0].clone(),
            ids[1].clone(),
            target.folder_id,
            account.mailbox_source_id,
        )
    };
    add_trash(&f);
    for id in [&archived_id, &moving_id] {
        f.db.execute(
            "UPDATE messages SET subject = 'Your verification code', from_address = 'auth@example.test', received_at = ?1 WHERE id = ?2",
            rusqlite::params![&now_str, id],
        )
        .unwrap();
        let (identity, blobs) = {
            let service = f.core.accounts().unwrap();
            (service.body_identity(id).unwrap(), service.body_blobs())
        };
        let blob = blobs.put(RAW).unwrap();
        let rendered = render::render(RAW, id).unwrap();
        let mut service = f.core.accounts().unwrap();
        assert!(service.body_begin(&identity).unwrap());
        assert!(service.body_commit(&identity, &blob, &rendered).unwrap());
    }
    // Simulate incoming rule `skip_inbox` (local archive) on `archived_id`.
    let archive_key: String = f
        .db
        .query_row(
            "SELECT CASE WHEN COALESCE(message_id_header, '') <> '' THEN 'm:' || message_id_header ELSE 'i:' || id END FROM messages WHERE id = ?1",
            [&archived_id],
            |r| r.get(0),
        )
        .unwrap();
    f.db.execute(
        "INSERT INTO message_archives (account_id, mailbox_source_id, archive_key, archived_at) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![&f.account, &source_id, &archive_key, &now_str],
    )
    .unwrap();
    // Simulate incoming rule `MoveToFolder` (queued move) on `moving_id`.
    let target_folder_id = {
        let service = f.core.accounts().unwrap();
        service
            .mail_folders(&f.account)
            .unwrap()
            .into_iter()
            .find(|folder| folder.role == crate::mail::FolderRole::Trash)
            .unwrap()
            .id
    };
    f.db.execute(
        "INSERT INTO message_moves (message_id, batch_id, account_id, mailbox_source_id, folder_id, uid_validity, uid, target_folder_id, due_at, created_at)
         VALUES (?1, 'move-batch-1', ?2, ?3, ?4, 7, 2, ?5, ?6, ?6)",
        rusqlite::params![&moving_id, &f.account, &source_id, &folder_id, &target_folder_id, &now_str],
    )
    .unwrap();

    // Neither archived nor moving mail is eligible for notification_verification_code.
    assert!(
        f.core
            .notification_verification_code(archived_id.clone())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        f.core
            .notification_verification_code(moving_id.clone())
            .await
            .unwrap()
            .is_none()
    );

    // Neither archived nor moving mail passes prepare_inbox_arrivals.
    let arrivals = vec![archived_id, moving_id]
        .into_iter()
        .map(|email_id| crate::events::NewMailMessage {
            email_id,
            from: crate::MailAddress {
                name: None,
                address: "auth@example.test".into(),
            },
            subject: "Your verification code".into(),
            received_at: now_str.clone(),
            is_priority: false,
            in_main_list: true,
        })
        .collect();
    let service = f.core.accounts().unwrap();
    let (inbox_mail, notification_mail) = service
        .prepare_inbox_arrivals(
            &f.account,
            "Test".into(),
            arrivals,
            &mut crate::events::NotificationChecks::default(),
        )
        .unwrap();
    assert!(inbox_mail.is_none());
    assert!(notification_mail.is_none());
}
