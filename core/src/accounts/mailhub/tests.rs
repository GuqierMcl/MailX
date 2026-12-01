use super::*;

#[path = "poll_tests.rs"]
mod poll_tests;
use crate::{
    FolderRole,
    imap::FolderStatus,
    mailhub::{Identity, Mode, Page},
    secrets::{SecretStoreError, test_support::MemorySecrets},
    storage::{Flag, LocalChange, messages::SyncTarget},
    sync::folders::FolderRecord,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use tempfile::TempDir;

#[derive(Default)]
struct Secrets {
    values: MemorySecrets,
    fail_set: AtomicBool,
}

impl SecretStore for Secrets {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
        self.values.get(key)
    }
    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
        if self.fail_set.load(Ordering::Relaxed) {
            return Err(SecretStoreError::Failed);
        }
        self.values.set(key, value)
    }
    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        self.values.delete(key)
    }
}

fn secret(value: &str) -> SecretValue {
    SecretValue::new(value.into())
}

fn identity() -> Identity {
    serde_json::from_value(json!({ "instanceId": "hub", "mailEpoch": "original", "name": "Fixture Hub", "apiVersion": 1, "capabilities": {"read": true} })).unwrap()
}

fn create(
    service: &mut AccountService,
    request_id: &str,
    endpoint: &str,
) -> Result<Account, AppError> {
    let id = new_id();
    let request = VerifyMailHubConnection {
        origin: endpoint.into(),
        token: secret("first-fixture-token"),
        route: RouteInput::Direct,
    };
    let (setup, route, writes) = service.prepare_mailhub(request, &id)?;
    let identity = identity();
    service.create_verified_mailhub(
        id,
        request_id.into(),
        serde_json::from_value(json!({"displayName":"Hub","color":null})).unwrap(),
        MailHubConnectionConfig {
            origin: setup.origin,
            instance_id: identity.instance_id,
            mail_epoch: identity.mail_epoch,
            name: identity.name,
        },
        setup.token,
        route,
        writes,
    )
}

fn cached_mail(service: &mut AccountService, account: &Account) -> (SyncTarget, String) {
    service
        .store_folders(
            &account.id,
            &account.mailbox_source_id,
            &[FolderRecord {
                remote_name: "INBOX".into(),
                parent_remote_name: None,
                name: "Inbox".into(),
                delimiter: None,
                role: FolderRole::Inbox,
                selectable: true,
                attributes: vec![],
                status: Some(FolderStatus {
                    messages: 0,
                    unseen: 0,
                    uid_next: Some(1),
                    uid_validity: Some(1),
                }),
            }],
        )
        .unwrap();
    let target = SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id: service
            .sync_folders(&account.id, &account.mailbox_source_id)
            .unwrap()
            .remove(0)
            .0,
        uid_validity: 1,
    };
    let page: Page = serde_json::from_value(json!({"items":[{
        "id":"delivery-1", "subject":"Cached fixture", "receivedAt":"2026-10-18T09:00:00Z",
        "fromEmail":"sender@example.test", "toEmail":"team@example.test", "rawSize":20
    }], "nextCursor":null, "deltaCursor":"opaque-1", "hasMore":false}))
    .unwrap();
    service
        .storage
        .apply_mailhub_page(
            &target,
            account.revision,
            &identity(),
            Mode::Bootstrap,
            page,
        )
        .unwrap();
    let email: String = service
        .storage
        .db
        .query_row(
            "SELECT id FROM messages WHERE account_id=?1",
            [&account.id],
            |r| r.get(0),
        )
        .unwrap();
    (target, email)
}

#[test]
fn lifecycle_deduplicates_and_rotates_only_the_same_origin_instance_and_epoch() {
    let path = TempDir::new().unwrap();
    let secrets = Arc::new(Secrets::default());
    let mut service = AccountService::open(path.path(), secrets.clone()).unwrap();
    let request_id = new_id();
    let account = create(
        &mut service,
        &request_id,
        " HTTPS://MAIL.EXAMPLE.TEST:443/ ",
    )
    .unwrap();
    let config = account.connection.mail_hub().unwrap();
    assert_eq!(config.origin, "https://mail.example.test");
    assert!(!account.connection.can_write_remote());
    assert!(account.authentication.submit().is_none());
    let serialized: Value = serde_json::to_value(&account).unwrap();
    assert_eq!(serialized["mailHub"]["instanceId"], "hub");
    assert!(!serialized.to_string().contains("first-fixture-token"));
    assert_eq!(
        create(&mut service, &request_id, "https://mail.example.test")
            .unwrap()
            .id,
        account.id
    );
    assert_eq!(
        create(&mut service, &new_id(), "https://mail.example.test/")
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let old_ref = service
        .storage
        .load(&account.id)
        .unwrap()
        .profiles
        .remove(0)
        .secret_ref;
    let (target, email) = cached_mail(&mut service, &account);

    for rejected in [
        MailHubConnectionConfig {
            origin: "https://other.example.test".into(),
            ..config.clone()
        },
        MailHubConnectionConfig {
            instance_id: "other".into(),
            ..config.clone()
        },
        MailHubConnectionConfig {
            mail_epoch: "other".into(),
            ..config.clone()
        },
    ] {
        assert_eq!(
            service
                .rotate_verified_mailhub(&account.id, 1, rejected, secret("rejected"))
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
    }
    assert_eq!(
        service
            .prepare_mailhub_rotation(&account.id, 1, secret("replacement"))
            .unwrap()
            .origin,
        config.origin
    );

    secrets.fail_set.store(true, Ordering::Relaxed);
    assert!(
        service
            .rotate_verified_mailhub(&account.id, 1, config.clone(), secret("interrupted"))
            .is_err()
    );
    assert_eq!(service.storage.journals().unwrap().len(), 1);
    drop(service);
    secrets.fail_set.store(false, Ordering::Relaxed);
    let mut service = AccountService::open(path.path(), secrets.clone()).unwrap();
    assert!(service.storage.journals().unwrap().is_empty());
    assert_eq!(
        service
            .mailhub_plan(&account.id)
            .unwrap()
            .token
            .expose_secret(),
        "first-fixture-token"
    );
    let rotated = service
        .rotate_verified_mailhub(&account.id, 1, config.clone(), secret("replacement"))
        .unwrap();
    let plan = service.mailhub_plan(&account.id).unwrap();
    plan.check_identity(&identity()).unwrap();
    assert_eq!(plan.revision, 2);
    assert_eq!(rotated.authentication.receive().generation, 2);
    assert_eq!(plan.mailbox_source_id, account.mailbox_source_id);
    assert_eq!(plan.token.expose_secret(), "replacement");
    assert!(secrets.get(&old_ref).unwrap().is_none());
    assert!(service.storage.get_email(&email).is_ok());
    assert_eq!(
        service
            .storage
            .mailhub_cursors(&target, &identity())
            .unwrap()
            .unwrap()
            .delta,
        "opaque-1"
    );
    assert_eq!(
        service
            .rotate_verified_mailhub(&account.id, 1, config.clone(), secret("stale"))
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let retained = service
        .storage
        .load(&account.id)
        .unwrap()
        .profiles
        .remove(0)
        .secret_ref;
    service
        .remove(RemoveAccountRequest {
            account_id: account.id.clone(),
            expected_revision: 2,
        })
        .unwrap();
    assert!(secrets.get(&retained).unwrap().is_none());
    assert!(service.storage.get_email(&email).is_err());
    assert_eq!(
        create(&mut service, &request_id, "https://mail.example.test")
            .unwrap_err()
            .code,
        ErrorCode::IdempotencyConflict
    );
    assert!(create(&mut service, &new_id(), "https://mail.example.test").is_ok());
}

#[test]
fn mailhub_is_not_a_sender_and_organizing_cannot_queue_remote_changes() {
    let path = TempDir::new().unwrap();
    let mut service =
        AccountService::open(path.path(), Arc::new(MemorySecrets::default())).unwrap();
    let account = create(&mut service, &new_id(), "https://mail.example.test").unwrap();
    assert!(!service.identities().unwrap()[0].can_send);
    let request = |account_id| {
        serde_json::from_value(json!({"clientMutationId":new_id(),"accountId":account_id,"to":[],"cc":[],"bcc":[],"subject":"fixture","bodyHtml":""})).unwrap()
    };
    let explicit = service.draft_create(request(Some(&account.id)), "", crate::DraftOrigin::User);
    assert_eq!(explicit.unwrap_err().code, ErrorCode::Forbidden);
    assert!(service.submit_plan(&account.id).is_err());
    let normal = service.create(serde_json::from_value(json!({"requestId":new_id(),"config":super::super::sync_plan::tests::config(json!({"kind":"direct"}))})).unwrap()).unwrap();
    let draft = service
        .draft_create(request(None), &account.id, crate::DraftOrigin::User)
        .unwrap();
    assert_eq!(draft.account_id, normal.id);
    // Even an imported draft with an ineligible sender cannot enter the queue.
    service
        .storage
        .db
        .execute(
            "UPDATE drafts SET account_id=?1 WHERE id=?2",
            rusqlite::params![account.id, draft.id],
        )
        .unwrap();
    let send = crate::QueueSendRequest {
        draft_id: draft.id,
        expected_revision: draft.revision,
        client_mutation_id: new_id(),
    };
    assert_eq!(
        service
            .prepare_send_scoped(&send, 5, Some(std::slice::from_ref(&account.id)))
            .err()
            .unwrap()
            .code,
        ErrorCode::Forbidden
    );
    let (target, email) = cached_mail(&mut service, &account);
    for flag in [Flag::Seen, Flag::Flagged] {
        assert_eq!(
            service.set_message_flag(&email, flag, true).unwrap(),
            LocalChange::LocalOnly
        );
    }
    let detail = service.storage.get_email(&email).unwrap();
    assert!(detail.summary.is_read && detail.summary.is_starred);
    assert!(
        service
            .pending_flag_changes(&account.id, 10)
            .unwrap()
            .is_empty()
    );
    let time = chrono::Utc::now();
    let delay = chrono::Duration::seconds(5);
    let selected = &[email];
    assert_eq!(
        service
            .schedule_deletion(selected, true, time, delay)
            .err()
            .unwrap()
            .code,
        ErrorCode::Forbidden
    );
    assert_eq!(
        service
            .schedule_move(selected, &target.folder_id, false, time, delay)
            .err()
            .unwrap()
            .code,
        ErrorCode::Forbidden
    );
    assert!(service.next_deletion_due(&account.id).unwrap().is_none());
    assert!(service.next_move_due(&account.id).unwrap().is_none());
    service.archive_messages(selected).unwrap();
    assert!(
        service
            .storage
            .get_email(&selected[0])
            .unwrap()
            .summary
            .archived
    );
}

#[tokio::test]
async fn setup_returns_the_identity_reported_by_the_https_service() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let tls = crate::net::test_support::TestTls::for_names(&["localhost"]);
    let accept = tokio_rustls::TlsAcceptor::from(tls.server.clone());
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = accept.accept(socket).await.unwrap();
        let mut request = vec![];
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
            assert!(request.len() <= 4096);
        }
        let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /v1/mailbox-client/connection http/1.1\r\n"));
        assert!(request.contains("\r\nauthorization: bearer x1-fixture\r\n"));
        let body = r#"{"apiVersion":1,"instanceId":"verified-id","mailEpoch":"verified-epoch","name":"Verified Hub","capabilities":{"read":true}}"#;
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        socket.shutdown().await.unwrap();
    });
    let path = TempDir::new().unwrap();
    let mut service =
        AccountService::open(path.path(), Arc::new(MemorySecrets::default())).unwrap();
    let id = new_id();
    let request = VerifyMailHubConnection {
        origin: format!("https://LOCALHOST:{port}/"),
        token: secret("x1-fixture"),
        route: RouteInput::Direct,
    };
    let (setup, route, writes) = service.prepare_mailhub(request, &id).unwrap();
    let mut client = Client::new(&setup.origin, setup.token.expose_secret(), &setup.route).unwrap();
    client.test_tls = Some(tls.client);
    let verified = setup.verify_client(client).await.unwrap();
    assert_eq!(verified.origin, format!("https://localhost:{port}"));
    assert_eq!(
        (
            &*verified.instance_id,
            &*verified.mail_epoch,
            &*verified.name
        ),
        ("verified-id", "verified-epoch", "Verified Hub")
    );
    assert!(service.list().unwrap().is_empty());
    let account = service
        .create_verified_mailhub(
            id,
            new_id(),
            serde_json::from_value(json!({"displayName":"Hub","color":null})).unwrap(),
            verified.clone(),
            setup.token,
            route,
            writes,
        )
        .unwrap();
    assert_eq!(
        service.get(&account.id).unwrap().connection.mail_hub(),
        Some(&verified)
    );
    server.await.unwrap();
}

#[tokio::test]
async fn verify_rejects_insecure_origins_and_proxy_failure() {
    let path = TempDir::new().unwrap();
    let core = MailxCore::open(
        path.path(),
        Arc::new(MemorySecrets::default()),
        tokio::runtime::Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    for address in [
        "http://localhost",
        "https://name:password@localhost",
        "https://localhost/path",
    ] {
        let error = core
            .verify_mailhub_connection(VerifyMailHubConnection {
                origin: address.into(),
                token: secret("fixture-token"),
                route: RouteInput::Direct,
            })
            .await
            .unwrap_err();
        assert_eq!(error.field.as_deref(), Some("origin"));
    }
    let port = crate::net::test_support::dead_port().await;
    let error = core
        .verify_mailhub_connection(VerifyMailHubConnection {
            origin: "https://localhost".into(),
            token: secret("fixture-token"),
            route: RouteInput::Custom {
                proxy_kind: ProxyKind::HttpConnect,
                host: "127.0.0.1".into(),
                port,
                dns: DnsPolicy::Proxy,
                image_proxy_dns: false,
                confirm_image_proxy_dns: false,
                authentication: None,
            },
        })
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::MailHubProxy);
    assert!(core.accounts_list().unwrap().is_empty());
}
