use super::*;
use crate::{CoreEvent, sync::manager::SyncPhase};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};

const IDENTITY: &str = r#"{"apiVersion":1,"instanceId":"hub","mailEpoch":"original","name":"Fixture Hub","capabilities":{"read":true}}"#;
const RAW: &str = "From: sender@example.test\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>safe text</p><script>alert(1)</script>\r\n--b\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=sample.txt\r\n\r\nfixture attachment\r\n--b--\r\n";

struct Fixture {
    listener: TcpListener,
    accept: TlsAcceptor,
}

impl Fixture {
    async fn request(&self, path: &str, token: &str) -> TlsStream<TcpStream> {
        timeout(Duration::from_secs(5), async {
            let (socket, _) = self.listener.accept().await.unwrap();
            let mut socket = self.accept.accept(socket).await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
                assert!(request.len() <= 8192);
            }
            let request = String::from_utf8(request).unwrap();
            assert_eq!(
                request.lines().next().unwrap(),
                format!("GET /v1/mailbox-client/{path} HTTP/1.1")
            );
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains(&format!("\r\nauthorization: bearer {token}\r\n"))
            );
            socket
        })
        .await
        .unwrap_or_else(|_| panic!("expected request for {path}"))
    }

    async fn json(&self, path: &str, body: &str) {
        respond(
            self.request(path, "first").await,
            "200 OK",
            "application/json",
            "",
            body,
        )
        .await;
    }
}

async fn respond(
    mut socket: TlsStream<TcpStream>,
    status: &str,
    mime: &str,
    headers: &str,
    body: &str,
) {
    socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}", body.len()).as_bytes()).await.unwrap();
    let _ = socket.shutdown().await;
}

fn header(id: &str) -> Value {
    json!({"id":id,"subject":id,"receivedAt":chrono::Utc::now().to_rfc3339(),"fromEmail":"sender@example.test","toEmail":"billing@example.test","rawSize":RAW.len()})
}

async fn drain_until(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<CoreEvent>,
    predicate: impl Fn(&CoreEvent) -> bool,
) -> Vec<String> {
    timeout(Duration::from_secs(5), async {
        let mut announced = vec![];
        loop {
            let event = events.recv().await.unwrap();
            if let CoreEvent::NewMail(mail) = &event {
                announced.extend(mail.messages.iter().map(|message| message.subject.clone()));
            }
            if predicate(&event) {
                return announced;
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn desktop_mailhub_polls_and_resumes_over_https_and_reads_safe_mime() {
    let tls = crate::net::test_support::TestTls::for_names(&["localhost"]);
    let fixture = Fixture {
        listener: TcpListener::bind("127.0.0.1:0").await.unwrap(),
        accept: TlsAcceptor::from(tls.server),
    };
    let origin = format!(
        "https://localhost:{}",
        fixture.listener.local_addr().unwrap().port()
    );
    let temp = TempDir::new().unwrap();
    let (events_tx, mut events) = tokio::sync::mpsc::unbounded_channel();
    let core = MailxCore::open(
        temp.path(),
        Arc::new(MemorySecrets::default()),
        tokio::runtime::Handle::current(),
        Arc::new(move |event: &CoreEvent| {
            let _ = events_tx.send(event.clone());
        }),
    )
    .unwrap();
    core.accounts().unwrap().mailhub_test_tls = Some(tls.client);
    let create = tokio::spawn({
        let core = core.clone();
        async move {
            core.create_mailhub_account(CreateMailHubAccountRequest {
                request_id: new_id(),
                connection: VerifyMailHubConnection {
                    origin,
                    token: secret("first"),
                    route: RouteInput::Direct,
                },
                profile: serde_json::from_value(json!({"displayName":"Hub","color":null})).unwrap(),
            })
            .await
            .unwrap()
        }
    });
    fixture.json("connection", IDENTITY).await;
    let account = create.await.unwrap();
    fixture.json("connection", IDENTITY).await;
    fixture.json("messages?mode=bootstrap", &json!({"items":[header("bootstrap")],"nextCursor":"h0","deltaCursor":"d0","hasMore":true}).to_string()).await;
    fixture.json("connection", IDENTITY).await;
    respond(
        fixture
            .request("messages?mode=delta&cursor=d0", "first")
            .await,
        "429 Too Many Requests",
        "application/json",
        "Retry-After: 2\r\n",
        "{}",
    )
    .await;
    assert!(
        drain_until(
            &mut events,
            |event| matches!(event, CoreEvent::Sync(state) if state.phase == SyncPhase::Failed)
        )
        .await
        .is_empty()
    );
    core.accounts_refresh_sync(&account.id).unwrap();
    core.accounts_refresh_sync(&account.id).unwrap();
    assert!(
        timeout(Duration::from_millis(1400), fixture.listener.accept())
            .await
            .is_err(),
        "manual refresh bypassed Retry-After"
    );
    fixture.json("connection", IDENTITY).await;
    fixture.json("messages?mode=delta&cursor=d0", &json!({"items":[header("bootstrap"),header("fresh")],"nextCursor":"d1","hasMore":false}).to_string()).await;
    fixture
        .json(
            "directory",
            r#"{"items":[{"email":"billing@example.test","projects":[]}],"nextCursor":"addr"}"#,
        )
        .await;
    fixture
        .json(
            "directory?cursor=addr",
            r#"{"items":[{"email":"empty@example.test","projects":[]}],"nextCursor":null}"#,
        )
        .await;
    fixture
        .json(
            "messages?mode=history&cursor=h0",
            &json!({"items":[header("history")],"nextCursor":null,"hasMore":false}).to_string(),
        )
        .await;
    // Bootstrap can emit an idle state before the first regular round. The last
    // history data revision proves that all three pages have been processed.
    assert_eq!(drain_until(&mut events, |event| matches!(event, CoreEvent::Sync(state) if state.phase == SyncPhase::Idle && state.folders.iter().any(|folder| folder.data_revision == 3))).await, ["fresh"]);
    let (fresh_id, history_id, snapshot) = {
        let service = core.accounts().unwrap();
        let message_id = |subject: &str| -> String {
            service
                .storage
                .db
                .query_row(
                    "SELECT id FROM messages WHERE subject = ?1",
                    [subject],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let snapshot: String = service
            .storage
            .db
            .query_row(
                "SELECT addresses_json FROM mailhub_directory WHERE account_id = ?1",
                [&account.id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(snapshot.contains("empty@example.test"));
        (message_id("fresh"), message_id("history"), snapshot)
    };

    // A new worker uses the saved delta, not bootstrap or completed history.
    core.sync.restart(&account.id);
    fixture.json("connection", IDENTITY).await;
    fixture
        .json(
            "messages?mode=delta&cursor=d1",
            &json!({"items":[header("fresh")],"nextCursor":"d2","hasMore":false}).to_string(),
        )
        .await;
    fixture
        .json("directory", r#"{"items":[],"nextCursor":"failed-page"}"#)
        .await;
    respond(
        fixture
            .request("directory?cursor=failed-page", "first")
            .await,
        "503 Service Unavailable",
        "application/json",
        "",
        "{}",
    )
    .await;
    assert!(
        drain_until(
            &mut events,
            |event| matches!(event, CoreEvent::Sync(state) if state.phase == SyncPhase::Idle)
        )
        .await
        .is_empty()
    );
    let saved: String = core
        .accounts()
        .unwrap()
        .storage
        .db
        .query_row(
            "SELECT addresses_json FROM mailhub_directory WHERE account_id = ?1",
            [&account.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, snapshot);

    core.sync.wake(&account.id);
    fixture.json("connection", IDENTITY).await;
    fixture
        .json(
            "messages?mode=delta&cursor=d2",
            r#"{"items":[],"nextCursor":"d2","hasMore":false}"#,
        )
        .await;
    assert!(
        drain_until(
            &mut events,
            |event| matches!(event, CoreEvent::Sync(state) if state.phase == SyncPhase::Idle)
        )
        .await
        .is_empty()
    );

    let fetch = tokio::spawn({
        let core = core.clone();
        let id = fresh_id.clone();
        async move { core.fetch_body(id).await.unwrap() }
    });
    fixture.json("connection", IDENTITY).await;
    respond(
        fixture.request("messages/fresh/raw", "first").await,
        "200 OK",
        "message/rfc822",
        "",
        RAW,
    )
    .await;
    let downloaded = fetch.await.unwrap();
    let doc = core.body_document(fresh_id.clone()).await.unwrap();
    assert!(doc.html.contains("safe text"));
    assert!(!doc.html.contains("<script"));
    let saved = core
        .attachment_content(fresh_id.clone(), downloaded.attachments[0].id.clone())
        .await
        .unwrap();
    assert_eq!(saved.info.file_name, "sample.txt");
    assert_eq!(saved.bytes, b"fixture attachment");

    // While a second body is in flight, rotate the credential. An old
    // revision cannot install a body; the previously cached copy stays readable.
    let stale = tokio::spawn({
        let core = core.clone();
        let id = history_id.clone();
        async move { core.fetch_body(id).await }
    });
    fixture.json("connection", IDENTITY).await;
    let old_raw = fixture.request("messages/history/raw", "first").await;
    let rotate = tokio::spawn({
        let core = core.clone();
        let id = account.id.clone();
        async move {
            core.rotate_mailhub_credential(RotateMailHubCredentialRequest {
                account_id: id,
                expected_revision: account.revision,
                token: secret("second"),
            })
            .await
            .unwrap()
        }
    });
    respond(
        fixture.request("connection", "second").await,
        "200 OK",
        "application/json",
        "",
        IDENTITY,
    )
    .await;
    rotate.await.unwrap();
    drop(old_raw);
    assert!(stale.await.unwrap().is_err());
    assert!(core.get_email(&history_id).unwrap().body.is_none());
    assert!(core.fetch_body(fresh_id).await.unwrap().body.is_some());
    // A remote epoch change stops the new worker before it asks for any page.
    let restored = IDENTITY.replace("original", "restored");
    respond(
        fixture.request("connection", "second").await,
        "200 OK",
        "application/json",
        "",
        &restored,
    )
    .await;
    assert!(drain_until(&mut events, |event| matches!(event, CoreEvent::Sync(state) if state.phase == SyncPhase::Failed && state.generation == 3)).await.is_empty());
    let rejected = tokio::spawn({
        let core = core.clone();
        async move { core.fetch_body(history_id).await.unwrap() }
    });
    respond(
        fixture.request("connection", "second").await,
        "200 OK",
        "application/json",
        "",
        &restored,
    )
    .await;
    assert_eq!(
        rejected.await.unwrap().body_failure,
        Some(crate::mail::BodyFailureCode::Stale)
    );
    assert!(
        timeout(Duration::from_millis(100), fixture.listener.accept())
            .await
            .is_err()
    );
}
