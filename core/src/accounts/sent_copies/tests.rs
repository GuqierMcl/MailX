use super::*;
use crate::{
    DraftOrigin, OutboxState, QueueSendRequest, ServerReplyInfo,
    accounts::sync_plan::tests::config,
    net::test_support::loopback_listener,
    secrets::test_support::MemorySecrets,
    send::{Clock, OutboxManager, SendConfig},
};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use uuid::Uuid;

fn uuid() -> String {
    Uuid::new_v4().to_string()
}

fn accepted(
    s: &mut AccountService,
    port: u16,
    route: serde_json::Value,
    folder_validity: Option<u32>,
    now: DateTime<Utc>,
) -> (String, String, String) {
    let mut cfg = config(route);
    cfg["imap"] = json!({"host":"localhost","port":port,"tls":"none","username":"filing-user"});
    let a = s
        .create(serde_json::from_value(json!({"requestId":uuid(),"config":cfg})).unwrap())
        .unwrap();
    let folder = uuid();
    s.storage.db.execute("INSERT INTO folders
        (id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at,uid_validity)
        VALUES (?1,?2,?3,'Sales','Sales','other',1,'[]',0,0,?4,?5)",params![folder,a.id,a.mailbox_source_id,stamp(now),folder_validity]).unwrap();
    let alias = s
        .identity_save(
            serde_json::from_value(
                json!({"accountId":a.id,"address":"sales@example.org","sentFolder":folder}),
            )
            .unwrap(),
        )
        .unwrap()
        .into_iter()
        .find_map(|i| i.id)
        .unwrap();
    let draft = s.draft_create(serde_json::from_value(json!({
        "accountId":a.id,"senderAddress":"sales@example.org","to":[{"name":null,"address":"client@example.org"}],
        "cc":[],"bcc":[],"subject":"filing","bodyHtml":"copy","clientMutationId":uuid()
    })).unwrap(),"",DraftOrigin::User).unwrap();
    let (item, _) = s
        .queue_send(
            &QueueSendRequest {
                draft_id: draft.id,
                expected_revision: draft.revision,
                client_mutation_id: uuid(),
                scheduled_at: None,
                watch_reply_until: None,
                openpgp: None,
            },
            0,
            now,
        )
        .unwrap();
    s.force_sending_for_tests(&[(&item.id, true)], now).unwrap();
    s.outbox_accept(
        &item.id,
        &ServerReplyInfo {
            code: Some(250),
            text: "ok".into(),
        },
        now,
    )
    .unwrap();
    s.identity_delete(&alias).unwrap();
    (item.id, a.id, folder)
}

fn start(s: &Arc<Mutex<AccountService>>, account: &str, clock: Clock) -> OutboxManager {
    let manager = OutboxManager::new(
        s,
        tokio::runtime::Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
        SendConfig {
            clock,
            ..Default::default()
        },
    );
    manager.start(account);
    manager
}

async fn stop(manager: OutboxManager, service: &Arc<Mutex<AccountService>>) {
    let tasks = manager.shutdown();
    while tasks.iter().any(|task| !task.is_finished()) {
        tokio::task::yield_now().await;
    }
    // Aborting an async task does not cancel an already running DB read.
    tokio::time::timeout(Duration::from_secs(5), async {
        while Arc::strong_count(service) > 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

async fn wait_for(s: &Arc<Mutex<AccountService>>, id: &str, check: impl Fn(&OutboxItem) -> bool) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let item = s.lock().unwrap().outbox_read(id).unwrap();
            assert_eq!(item.state, OutboxState::Accepted);
            if check(&item) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn lost_append_response_restarts_with_search_after_alias_deletion() {
    let dir = tempfile::TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let clock = Clock::manual(Utc::now());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let direct = loopback_listener().await;
    let imap_port = direct.local_addr().unwrap().port();
    let (proxy, destinations) =
        crate::net::test_support::fake_socks5(listener.local_addr().unwrap().port()).await;
    let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();
    let (id, account, _) = accepted(
        &mut service,
        imap_port,
        json!({"kind":"custom","proxyKind":"socks5","host":"127.0.0.1","port":proxy,"dns":"proxy","authentication":null}),
        None,
        clock.now(),
    );
    let mime = service.outbox_mime(&id).unwrap();
    let message_id = service.outbox_read(&id).unwrap().message_id;
    let peer = tokio::spawn(async move {
        for retry in [false, true] {
            let (socket, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(socket);
            io.write_all(b"* OK imap ready\r\n").await.unwrap();
            loop {
                let mut line = String::new();
                assert!(io.read_line(&mut line).await.unwrap() > 0);
                let (tag, cmd) = line.trim_end().split_once(' ').unwrap();
                let data = if cmd.starts_with("LOGIN ") {
                    assert!(cmd.contains("filing-user") && cmd.contains("mail-secret"));
                    String::new()
                } else if cmd == "CAPABILITY" {
                    "* CAPABILITY IMAP4rev1 UIDPLUS LITERAL+ APPENDLIMIT=1000000\r\n".to_owned()
                } else if !retry && cmd.starts_with("APPEND ") {
                    assert!(
                        cmd.contains("\"Sales\"") && cmd.ends_with(&format!("{{{}+}}", mime.len()))
                    );
                    let mut bytes = vec![0; mime.len() + 2];
                    io.read_exact(&mut bytes).await.unwrap();
                    assert_eq!(bytes[..mime.len()], mime);
                    break; // server committed the literal, then lost its tagged response
                } else if cmd.starts_with("EXAMINE ") {
                    assert!(cmd.contains("Sales"));
                    "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] current generation\r\n".to_owned()
                } else if retry && cmd.starts_with("UID SEARCH ") {
                    assert!(cmd.contains(&message_id));
                    "* SEARCH 42\r\n".to_owned()
                } else if retry && cmd.starts_with("UID FETCH 42 ") {
                    let header = format!("Message-ID: {message_id}\r\n\r\n");
                    let reply = format!(
                        "* 1 FETCH (UID 42 BODY[HEADER.FIELDS (MESSAGE-ID)]<0> {{{}}}\r\n{header})\r\n{tag} OK fetched\r\n",
                        header.len()
                    );
                    io.write_all(reply.as_bytes()).await.unwrap();
                    break;
                } else {
                    panic!("unexpected IMAP operation: {cmd}");
                };
                io.write_all(format!("{data}{tag} OK done\r\n").as_bytes())
                    .await
                    .unwrap();
            }
        }
    });
    let service = Arc::new(Mutex::new(service));
    let manager = start(&service, &account, clock.clone());
    wait_for(&service, &id, |i| {
        i.copy_error.as_deref() == Some("protocol")
    })
    .await;
    stop(manager, &service).await;
    // Even loss of the local snapshot cannot hide a successful remote write.
    service
        .lock()
        .unwrap()
        .storage
        .db
        .execute(
            "UPDATE outbox SET snapshot_hash=NULL,snapshot_size=NULL WHERE id=?1",
            [&id],
        )
        .unwrap();
    drop(service);

    let service = Arc::new(Mutex::new(
        AccountService::open(dir.path(), secrets).unwrap(),
    ));
    clock.advance(Duration::from_secs(31));
    let manager = start(&service, &account, clock);
    wait_for(&service, &id, |i| {
        i.copy_status == crate::SentCopyStatus::Written
    })
    .await;
    peer.await.unwrap();
    let target = format!("localhost:{imap_port}");
    assert_eq!(*destinations.lock().unwrap(), [target.clone(), target]);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), direct.accept())
            .await
            .is_err()
    );
    assert_eq!(
        service
            .lock()
            .unwrap()
            .storage
            .db
            .query_row(
                "SELECT copy_attempts, copy_uid_validity, copy_uid, copy_target_uid_validity FROM outbox WHERE id=?1",
                [&id],
                |r| Ok((
                    r.get::<_, u32>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, u32>(2)?,
                    r.get::<_, u32>(3)?
                ))
            )
            .unwrap(),
        (2, 7, 42, 7)
    );
    stop(manager, &service).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_uses_no_attempt_while_the_server_limits_sign_ins() {
    let dir = tempfile::TempDir::new().unwrap();
    let listener = loopback_listener().await;
    let clock = Clock::manual(Utc::now());
    let mut service = AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
    let (id, account, _) = accepted(
        &mut service,
        listener.local_addr().unwrap().port(),
        json!({"kind":"direct"}),
        None,
        clock.now(),
    );
    let gate = service.sync_plan(&account).ok().unwrap().sign_in;
    gate.refuse();
    let service = Arc::new(Mutex::new(service));
    let manager = start(&service, &account, clock);
    let attempts = || {
        let service = service.lock().unwrap();
        let sql = "SELECT copy_attempts FROM outbox WHERE id=?1";
        let count = |row: &rusqlite::Row<'_>| row.get::<_, u32>(0);
        service.storage.db.query_row(sql, [&id], count).unwrap()
    };
    assert!(
        tokio::time::timeout(Duration::from_millis(300), listener.accept())
            .await
            .is_err()
    );
    assert_eq!(attempts(), 0);
    gate.allow_now();
    let connection = tokio::time::timeout(Duration::from_secs(15), listener.accept()).await;
    assert_eq!(attempts(), 1);
    drop(connection.unwrap());
    stop(manager, &service).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn inbox_delivery_cannot_skip_append_and_same_named_replacement_cannot_receive_it() {
    for live_validity in [7, 8] {
        let dir = tempfile::TempDir::new().unwrap();
        let listener = loopback_listener().await;
        let clock = Clock::manual(Utc::now());
        let mut service =
            AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let (id, account, folder) = accepted(
            &mut service,
            listener.local_addr().unwrap().port(),
            json!({"kind":"direct"}),
            Some(7),
            clock.now(),
        );
        let target = crate::storage::messages::SyncTarget {
            account_id: account.clone(),
            mailbox_source_id: service.get(&account).unwrap().mailbox_source_id,
            folder_id: folder.clone(),
            uid_validity: 7,
        };
        service
            .storage
            .db
            .execute("UPDATE folders SET role='inbox' WHERE id=?1", [&folder])
            .unwrap();
        service
            .ensure_generation(&target, "2026-12-01")
            .unwrap()
            .unwrap();
        let message_id = service.outbox_read(&id).unwrap().message_id;
        let incoming = crate::sync::headers::parse_header(
            &crate::imap::RemoteHeader {
                provider_identity: None,
                uid: 1,
                flags: vec![],
                internal_date: None,
                size: None,
                header: format!("From: sales@example.org\r\nMessage-ID: {message_id}\r\n\r\n")
                    .into_bytes(),
            },
            clock.now(),
            crate::providers::for_imap_host("localhost"),
        );
        service
            .store_message_batch(&target, &[incoming], 1)
            .unwrap()
            .unwrap();
        let mime = service.outbox_mime(&id).unwrap();
        assert_eq!(
            service.outbox_read(&id).unwrap().copy_status,
            crate::SentCopyStatus::Pending
        );
        let peer = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(socket);
            io.write_all(b"* OK ready\r\n").await.unwrap();
            loop {
                let mut line = String::new();
                if io.read_line(&mut line).await.unwrap() == 0 {
                    return false;
                }
                let (tag, cmd) = line.trim_end().split_once(' ').unwrap();
                let data = if cmd.starts_with("LOGIN ") {
                    String::new()
                } else if cmd == "CAPABILITY" {
                    "* CAPABILITY IMAP4rev1\r\n".to_owned()
                } else if cmd == "EXAMINE \"Sales\"" {
                    format!("* 1 EXISTS\r\n* OK [UIDVALIDITY {live_validity}] selected\r\n")
                } else if cmd.starts_with("APPEND \"Sales\" ") {
                    assert_eq!(live_validity, 7, "worker selected a recreated target");
                    io.write_all(b"+ ready\r\n").await.unwrap();
                    let mut bytes = vec![0; mime.len() + 2];
                    io.read_exact(&mut bytes).await.unwrap();
                    assert_eq!(bytes[..mime.len()], mime);
                    io.write_all(format!("{tag} OK stored\r\n").as_bytes())
                        .await
                        .unwrap();
                    return true;
                } else {
                    panic!("unexpected operation {cmd}");
                };
                io.write_all(format!("{data}{tag} OK done\r\n").as_bytes())
                    .await
                    .unwrap();
            }
        });
        let service = Arc::new(Mutex::new(service));
        let manager = start(&service, &account, clock);
        wait_for(&service, &id, |item| {
            if live_validity == 7 {
                item.copy_status == crate::SentCopyStatus::Written
            } else {
                item.copy_error.as_deref() == Some("folderUnavailable")
            }
        })
        .await;
        assert_eq!(peer.await.unwrap(), live_validity == 7);
        stop(manager, &service).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn removed_frozen_folder_fails_without_connecting_and_manual_retry_preserves_target() {
    let dir = tempfile::tempdir().unwrap();
    let listener = loopback_listener().await;
    let mut service = AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
    let clock = Clock::manual(Utc::now());
    let (id, account, folder) = accepted(
        &mut service,
        listener.local_addr().unwrap().port(),
        json!({"kind":"direct"}),
        None,
        clock.now(),
    );
    service
        .storage
        .db
        .execute("DELETE FROM folders WHERE id=?1", [&folder])
        .unwrap();
    let service = Arc::new(Mutex::new(service));
    let manager = start(&service, &account, clock.clone());
    wait_for(&service, &id, |i| {
        i.copy_error.as_deref() == Some("folderUnavailable")
    })
    .await;
    assert_eq!(
        service
            .lock()
            .unwrap()
            .retry_sent_copy(&id, clock.now())
            .unwrap()
            .copy_status,
        crate::SentCopyStatus::Pending
    );
    manager.wake(&account);
    wait_for(&service, &id, |i| {
        i.copy_error.as_deref() == Some("folderUnavailable")
    })
    .await;
    clock.advance(Duration::from_secs(3600));
    assert_eq!(
        service
            .lock()
            .unwrap()
            .storage
            .db
            .query_row(
                "SELECT copy_folder_id,copy_status,copy_attempts FROM outbox WHERE id=?1",
                [&id],
                |r| Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u32>(2)?
                ))
            )
            .unwrap(),
        (folder, "failed".to_owned(), 1)
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
    stop(manager, &service).await;
}

#[test]
fn manual_retry_binds_only_a_missing_default_and_snapshot_survives_local_removal() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
    let now = Utc::now();
    let (id, account, folder) = accepted(&mut service, 143, json!({"kind":"direct"}), None, now);
    service.storage.db.execute("UPDATE outbox SET copy_folder_id=NULL,copy_status='failed',copy_error='noFolder' WHERE id=?1",[&id]).unwrap();
    service
        .storage
        .db
        .execute("UPDATE folders SET role='sent' WHERE id=?1", [&folder])
        .unwrap();
    service.retry_sent_copy(&id, now).unwrap();
    assert_eq!(
        service.sent_copy_target(&id, None).unwrap(),
        Ok("Sales".to_owned())
    );
    service
        .storage
        .db
        .execute("UPDATE folders SET selectable=0 WHERE id=?1", [&folder])
        .unwrap();
    assert_eq!(
        service.sent_copy_target(&id, None).unwrap(),
        Err("folderUnavailable")
    );
    service
        .storage
        .db
        .execute(
            "UPDATE accounts SET mailbox_source_id=?1 WHERE id=?2",
            params![uuid(), account],
        )
        .unwrap();
    assert_eq!(
        service.sent_copy_target(&id, None).unwrap(),
        Err("sourceChanged")
    );
    service
        .remove_local_copy(&format!("local-sent:{id}"), now)
        .unwrap();
    assert!(service.outbox_mime(&id).is_ok());
    assert!(
        service
            .finish_sent_copy(&id, 0, CopyResult::Written(None), now)
            .unwrap()
    );
    assert!(service.outbox_mime(&id).is_err());
}
