use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};
use uuid::Uuid;

use super::*;
use crate::{
    accounts::{AccountService, sync_plan::tests::config, types::ProxyKind},
    imap::FolderStatus,
    mail::{EmailListQuery, FolderRole, render},
    mailhub::{Client, Error, origin},
    net::{
        NetRoute,
        test_support::{TestTls, dead_port, fake_http_connect, fake_socks5, proxy_route},
    },
    secrets::test_support::MemorySecrets,
    sync::folders::FolderRecord,
};

const AUTH: &str = "fixture-bearer";
const IDENTITY: &str = r#"{"apiVersion":1,"instanceId":"instance","mailEpoch":"one","name":"Test Hub","capabilities":{"read":true}}"#;
const CONNECTION: &str = "/v1/mailbox-client/connection";

async fn fixture(
    replies: Vec<(&'static str, &'static str, String)>,
) -> (u16, TestTls, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let tls = TestTls::for_names(&["localhost"]);
    let accept = tokio_rustls::TlsAcceptor::from(tls.server.clone());
    let task = tokio::spawn(async move {
        for (path, headers, body) in replies {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = accept.accept(socket).await.unwrap();
            let mut request = vec![];
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
                assert!(request.len() <= 4096);
            }
            let text = String::from_utf8(request).unwrap().to_ascii_lowercase();
            assert!(text.starts_with(&format!("get {} http/1.1\r\n", path.to_ascii_lowercase())));
            assert!(text.contains("\r\nauthorization: bearer fixture-bearer\r\n"));
            socket.write_all(format!("HTTP/1.1 {headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        }
    });
    (port, tls, task)
}

fn client<'a>(port: u16, tls: &TestTls, route: &'a NetRoute) -> Client<'a> {
    let mut client = Client::new(&format!("https://localhost:{port}"), AUTH, route).unwrap();
    client.test_tls = Some(tls.client.clone());
    client
}

const JSON: &str = "200 OK\r\nContent-Type: application/json";

fn item(id: &str, subject: &str) -> serde_json::Value {
    json!({"id":id,"subject":subject,"receivedAt":"2026-10-18T09:00:00Z", "fromEmail":"sender@example.test","toEmail":"team@example.test","rawSize":420,"messageId":"same@example.test","project":{"id":"p","name":"Team"}})
}

#[tokio::test]
async fn https_pages_commit_with_cursors_and_feed_existing_inbox_search_and_mime() {
    let delta = json!({"items":[item("older","Existing"), item("new/one","Fresh mail")],"nextCursor":"d1","hasMore":false}).to_string();
    let mut historical = item("oldest", "More history");
    historical["project"] = json!(null);
    historical["toEmail"] = json!("discovered@example.test");
    let mime = concat!(
        "From: Sender <sender@example.test>\r\nTo: team@example.test\r\nMIME-Version: 1.0\r\n",
        "Content-Type: multipart/mixed; boundary=fixture\r\n\r\n--fixture\r\nContent-Type: text/html\r\n\r\n",
        "<p>Hello</p><script>alert(1)</script>\r\n--fixture\r\nContent-Type: text/plain\r\n",
        "Content-Disposition: attachment; filename=note.txt\r\n\r\nfixture bytes\r\n--fixture--\r\n"
    );
    let (port, tls, server) = fixture(vec![
        (CONNECTION, JSON, IDENTITY.into()),
        ("/v1/mailbox-client/directory", JSON, json!({"items":[{"email":"empty@example.test","projects":[{"id":"p","name":"Team"}]}],"nextCursor":"a +="}).to_string()),
        ("/v1/mailbox-client/directory?cursor=a+%2B%3D", JSON, json!({"items":[],"nextCursor":null}).to_string()),
        ("/v1/mailbox-client/messages?mode=bootstrap", JSON, json!({"items":[item("older","Existing")],"nextCursor":"h0","deltaCursor":"d0","hasMore":true}).to_string()),
        ("/v1/mailbox-client/messages?mode=delta&cursor=d0", JSON, delta.clone()),
        ("/v1/mailbox-client/messages?mode=delta&cursor=d0", JSON, delta),
        ("/v1/mailbox-client/messages?mode=history&cursor=h0", JSON, json!({"items":[historical],"nextCursor":null,"hasMore":false}).to_string()),
        ("/v1/mailbox-client/messages?mode=delta&cursor=d1", JSON, json!({"items":[],"nextCursor":"d1","hasMore":false}).to_string()),
        ("/v1/mailbox-client/messages/new%2Fone/raw", "200 OK\r\nContent-Type: message/rfc822", mime.into()),
    ]).await;
    let route = NetRoute::default();
    let client = client(port, &tls, &route);
    let mut identity = client.connection().await.unwrap();
    assert_eq!(identity.name, "Test Hub");
    let directory = client.directory(None).await.unwrap();
    assert_eq!(directory.items[0].email, "empty@example.test");
    assert_eq!(directory.items[0].projects[0].name, "Team");
    assert!(
        client
            .directory(directory.next_cursor.as_deref())
            .await
            .unwrap()
            .next_cursor
            .is_none()
    );

    let temp = TempDir::new().unwrap();
    let mut service =
        AccountService::open(temp.path(), Arc::new(MemorySecrets::default())).unwrap();
    // Only the local account and inbox scaffold is shared with the IMAP fixture;
    // no IMAP connection is opened, and all pages arrive over MailHub HTTPS.
    let account = service.create(serde_json::from_value(json!({ "requestId": Uuid::new_v4().to_string(), "config": config(json!({"kind":"direct"})) })).unwrap()).unwrap();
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
    let inbox = service
        .sync_folders(&account.id, &account.mailbox_source_id)
        .unwrap()
        .remove(0);
    let target = SyncTarget {
        account_id: account.id,
        mailbox_source_id: account.mailbox_source_id,
        folder_id: inbox.0,
        uid_validity: 1,
    };
    drop(service);
    let mut storage = Storage::open(temp.path()).unwrap();
    assert!(
        storage
            .mailhub_directory(&target.account_id, &target.mailbox_source_id)
            .unwrap()
            .addresses
            .is_empty()
    );
    storage
        .replace_mailhub_directory(&target.account_id, directory.items)
        .unwrap();
    let bootstrap = client.messages(Mode::Bootstrap).await.unwrap();
    assert!(bootstrap.has_more);
    assert_eq!(
        storage
            .apply_mailhub_page(
                &target,
                account.revision,
                &identity,
                Mode::Bootstrap,
                bootstrap
            )
            .unwrap()
            .len(),
        1
    );

    let failure = "CREATE TEMP TRIGGER test_failure BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'test'); END;";
    storage.db.execute_batch(failure).unwrap();
    let mode = Mode::Delta("d0");
    assert!(
        storage
            .apply_mailhub_page(
                &target,
                account.revision,
                &identity,
                mode,
                client.messages(mode).await.unwrap()
            )
            .is_err()
    );
    drop(storage);
    let mut storage = Storage::open(temp.path()).unwrap();
    let saved = storage
        .mailhub_cursors(&target, &identity)
        .unwrap()
        .unwrap();
    assert_eq!(
        (saved.history.as_deref(), saved.delta.as_str()),
        (Some("h0"), "d0")
    );
    let new = storage
        .apply_mailhub_page(
            &target,
            account.revision,
            &identity,
            mode,
            client.messages(mode).await.unwrap(),
        )
        .unwrap();
    assert_eq!(new.len(), 1, "a repeated remote ID is not an arrival");
    let mode = Mode::History(saved.history.as_deref().unwrap());
    assert_eq!(
        storage
            .apply_mailhub_page(
                &target,
                account.revision,
                &identity,
                mode,
                client.messages(mode).await.unwrap()
            )
            .unwrap()
            .len(),
        1
    );
    let mode = Mode::Delta("d1");
    assert!(
        storage
            .apply_mailhub_page(
                &target,
                account.revision,
                &identity,
                mode,
                client.messages(mode).await.unwrap()
            )
            .unwrap()
            .is_empty()
    );

    let id = storage.mailhub_remote_id(&target, new[0]).unwrap().unwrap();
    identity.mail_epoch = "restored".into();
    assert!(storage.mailhub_cursors(&target, &identity).is_err());
    let directory = storage
        .mailhub_directory(&target.account_id, &target.mailbox_source_id)
        .unwrap();
    drop(storage);
    let service = AccountService::open(temp.path(), Arc::new(MemorySecrets::default())).unwrap();
    let inbox = EmailListQuery {
        folder_role: Some(FolderRole::Inbox),
        ..Default::default()
    };
    assert_eq!(
        directory.addresses,
        [
            "discovered@example.test",
            "empty@example.test",
            "team@example.test"
        ]
    );
    assert_eq!(directory.projects[0].id, "p");
    use crate::MailHubFilter;
    let project = EmailListQuery {
        account_ids: Some(vec![target.account_id.clone()]),
        mail_hub: Some(MailHubFilter::Project { id: "p".into() }),
        limit: Some(1),
        ..inbox.clone()
    };
    let first = service.list_emails(&project).unwrap();
    let second = service
        .list_emails(&EmailListQuery {
            cursor: first.next_cursor.clone(),
            ..project.clone()
        })
        .unwrap();
    assert_eq!(second.items.len(), 1);
    assert_ne!(first.items[0].id, second.items[0].id);
    assert!(second.next_cursor.is_none());
    for (scope, count) in [
        (
            MailHubFilter::Address {
                address: "empty@example.test".into(),
            },
            0,
        ),
        (
            MailHubFilter::Address {
                address: "discovered@example.test".into(),
            },
            1,
        ),
        (MailHubFilter::Unclassified, 1),
    ] {
        let result = service
            .list_emails(&EmailListQuery {
                mail_hub: Some(scope),
                text: Some("history".into()),
                ..project.clone()
            })
            .unwrap();
        assert_eq!(result.items.len(), count);
    }
    let listed = service.list_emails(&inbox).unwrap();
    assert_eq!(
        listed.items.len(),
        3,
        "RFC Message-ID does not deduplicate distinct deliveries"
    );
    assert!(listed.coverage.headers_complete);
    assert!(!listed.coverage.history_reached_end);
    assert_eq!(
        service
            .list_emails(&EmailListQuery {
                text: Some("Fresh".into()),
                ..inbox
            })
            .unwrap()
            .items
            .len(),
        1
    );
    let raw = client.raw(&id).await.unwrap();
    let rendered = render::render(&raw, "local-id").unwrap();
    let html = rendered.sanitized_html.as_deref().unwrap();
    assert!(html.contains("Hello"));
    assert!(!html.contains("alert(1)"));
    let attachment = rendered
        .parts
        .iter()
        .find(|part| part.filename.as_deref() == Some("note.txt"))
        .unwrap();
    assert_eq!(
        render::attachment_content(&raw, attachment.part_index)
            .unwrap()
            .bytes,
        b"fixture bytes"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn strictly_https_never_follows_redirects_or_falls_back_from_proxy() {
    assert_eq!(
        origin("https://EXAMPLE.TEST:443").unwrap().as_str(),
        "https://example.test/"
    );
    for invalid in [
        "http://example.test",
        "https://foo@example.test",
        "https://example.test/path",
        "https://example.test/?query",
        "https://example.test/#fragment",
    ] {
        assert_eq!(origin(invalid), Err(Error::InvalidOrigin));
    }
    let (port, tls, server) = fixture(vec![
        (
            CONNECTION,
            "302 Found\r\nLocation: http://elsewhere.example.test/redirect",
            String::new(),
        ),
        (
            CONNECTION,
            "429 Too Many Requests\r\nRetry-After: 93",
            r#"{"code":"rate_limited"}"#.into(),
        ),
        (CONNECTION, JSON, IDENTITY.into()),
        (CONNECTION, JSON, IDENTITY.into()),
    ])
    .await;
    let direct = NetRoute::default();
    assert!(matches!(
        client(port, &tls, &direct).connection().await,
        Err(Error::Protocol)
    ));
    let (proxy, http_seen) = fake_http_connect(port).await;
    assert!(
        matches!(client(port, &tls, &proxy_route(ProxyKind::HttpConnect, proxy)).connection().await, Err(Error::Unavailable(Some(delay))) if delay.as_secs() == 93)
    );
    assert_eq!(http_seen.lock().unwrap().len(), 1);
    let (proxy, socks_seen) = fake_socks5(port).await;
    assert!(
        client(port, &tls, &proxy_route(ProxyKind::Socks5, proxy))
            .connection()
            .await
            .is_ok()
    );
    assert_eq!(socks_seen.lock().unwrap().len(), 1);
    assert!(matches!(
        client(
            port,
            &tls,
            &proxy_route(ProxyKind::HttpConnect, dead_port().await)
        )
        .connection()
        .await,
        Err(Error::Proxy)
    ));
    assert!(client(port, &tls, &direct).connection().await.is_ok());
    server.await.unwrap();
}
