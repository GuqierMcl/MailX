use super::*;

use crate::accounts::messages::SyncTarget;
use crate::accounts::sync_plan::tests::{config, connection_update};
use crate::accounts::types::Account;
use crate::imap::{FolderStatus, ImapLogin};
use crate::mail::{BodyState, EmailListQuery, FolderRole};
use crate::secrets::{SecretValue, test_support::MemorySecrets};
use crate::sync::{folders::FolderRecord, headers::MessageRecord};
use serde_json::json;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

mod graph;
mod originals;
mod retention;

pub(crate) struct Fixture {
    pub(crate) _directory: TempDir,
    pub(crate) service: Arc<Mutex<AccountService>>,
    pub(crate) manager: Arc<BodyManager>,
    pub(crate) account: Account,
    pub(crate) target: SyncTarget,
    pub(crate) messages: Vec<String>,
    pub(crate) diagnostics: Arc<Mutex<Vec<crate::diagnostics::DiagnosticEvent>>>,
    pub(crate) connections:
        mpsc::UnboundedReceiver<oneshot::Sender<Result<imap::Session, ImapError>>>,
}

pub(crate) fn create_account(service: &mut AccountService, label: &str) -> Account {
    create_account_at(service, label, "imap.example.com")
}
fn create_account_at(service: &mut AccountService, label: &str, host: &str) -> Account {
    let mut value = config(json!({"kind":"direct"}));
    value["imap"]["host"] = json!(host);
    value["emailAddress"] = json!(format!("{label}@example.test"));
    value["imap"]["username"] = json!(label);
    service
        .create(
            serde_json::from_value(json!({
                "requestId": Uuid::new_v4().to_string(), "config": value
            }))
            .unwrap(),
        )
        .unwrap()
}

pub(crate) fn seed(
    service: &mut AccountService,
    account: &Account,
    sizes: &[Option<u32>],
) -> (SyncTarget, Vec<String>) {
    let target = seed_folder(service, account, sizes.len() as u32, 7);
    let messages = seed_messages(service, &target, sizes);
    (target, messages)
}

fn seed_folder(
    service: &mut AccountService,
    account: &Account,
    count: u32,
    uid_validity: u32,
) -> SyncTarget {
    service
        .store_folders(
            &account.id,
            &account.mailbox_source_id,
            &[FolderRecord {
                remote_name: "INBOX".into(),
                parent_remote_name: None,
                name: "INBOX".into(),
                delimiter: Some("/".into()),
                role: FolderRole::Inbox,
                selectable: true,
                attributes: Vec::new(),
                status: Some(FolderStatus {
                    messages: count,
                    unseen: count,
                    uid_next: Some(count + 1),
                    uid_validity: Some(uid_validity),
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
    let target = SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id,
        uid_validity,
    };
    service.ensure_generation(&target, "2026-09-19").unwrap();
    target
}

fn seed_messages(
    service: &mut AccountService,
    target: &SyncTarget,
    sizes: &[Option<u32>],
) -> Vec<String> {
    let records: Vec<_> = sizes
        .iter()
        .enumerate()
        .map(|(index, size)| MessageRecord {
            uid: index as u32 + 1,
            message_id_header: Some(format!("fixture-{index}@example.test")),
            original_message_id: None,
            provider_identity: None,
            server_received_at: false,
            sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
            in_reply_to: None,
            references_header: None,
            subject: format!("Synthetic {index}"),
            from_name: None,
            from_address: "fixture@example.test".into(),
            to_addresses: Vec::new(),
            cc_addresses: Vec::new(),
            reply_to_addresses: Vec::new(),
            received_at: "2026-10-19T00:00:00.000Z".into(),
            sent_at: None,
            size: *size,
            is_read: false,
            is_flagged: false,
            flags: Vec::new(),
            has_attachment: false,
            detected_category: crate::mail::MailCategory::personal(),
            is_code_candidate: false,
            list_unsubscribe: None,
        })
        .collect();
    service
        .store_message_batch(target, &records, records.len() as u32)
        .unwrap();
    let items = service
        .list_emails(&EmailListQuery {
            folder_id: Some(target.folder_id.clone()),
            ..EmailListQuery::default()
        })
        .unwrap()
        .items;
    (0..sizes.len())
        .map(|index| {
            items
                .iter()
                .find(|item| item.subject == format!("Synthetic {index}"))
                .unwrap()
                .id
                .clone()
        })
        .collect()
}

pub(crate) fn fixture(sizes: &[Option<u32>]) -> Fixture {
    fixture_at(sizes, "imap.example.com")
}
fn fixture_at(sizes: &[Option<u32>], host: &str) -> Fixture {
    let directory = TempDir::new().unwrap();
    let mut service =
        AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
    let account = create_account_at(&mut service, "first", host);
    let (target, messages) = seed(&mut service, &account, sizes);
    let service = Arc::new(Mutex::new(service));
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let sink_events = diagnostics.clone();
    let sink: DiagnosticSink = Arc::new(move |event| {
        sink_events.lock().unwrap().push(event);
    });
    let manager = BodyManager::new(&service, Handle::current(), Some(sink));
    let (connector, connections) = mpsc::unbounded_channel();
    manager.set_test_connector(connector);
    let manager = Arc::new(manager);
    Fixture {
        _directory: directory,
        service,
        manager,
        account,
        target,
        messages,
        diagnostics,
        connections,
    }
}

pub(crate) fn fetch(fixture: &Fixture, index: usize) -> JoinHandle<Result<EmailDetail, AppError>> {
    let manager = fixture.manager.clone();
    let id = fixture.messages[index].clone();
    tokio::spawn(async move { manager.fetch(id).await })
}

pub(crate) async fn tagged_command(server: &mut BufReader<DuplexStream>, expected: &str) -> String {
    let mut command = String::new();
    server.read_line(&mut command).await.unwrap();
    let (tag, value) = command.trim_end().split_once(' ').unwrap();
    assert_eq!(value, expected);
    tag.into()
}

pub(crate) async fn session(
    uid: u32,
    validity: u32,
    raw: &'static [u8],
) -> (imap::Session, oneshot::Sender<()>, JoinHandle<()>) {
    session_for(uid, validity, 7, raw).await
}

/// As [`session`] for a stored UIDVALIDITY other than 7: the server only
/// serves the body when it reports `validity == stored`.
pub(crate) async fn session_for(
    uid: u32,
    validity: u32,
    stored: u32,
    raw: &'static [u8],
) -> (imap::Session, oneshot::Sender<()>, JoinHandle<()>) {
    session_with_updates(uid, validity, stored, raw, "").await
}

async fn session_with_updates(
    uid: u32,
    validity: u32,
    stored: u32,
    raw: impl AsRef<[u8]> + Send + 'static,
    updates: &'static str,
) -> (imap::Session, oneshot::Sender<()>, JoinHandle<()>) {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let (release, released) = oneshot::channel();
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server
            .get_mut()
            .write_all(b"* OK synthetic\r\n")
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "LOGIN \"fixture\" \"synthetic-password\"").await;
        server
            .get_mut()
            .write_all(format!("{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "CAPABILITY").await;
        server
            .get_mut()
            .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "EXAMINE \"INBOX\"").await;
        server
            .get_mut()
            .write_all(
                format!("* OK [UIDVALIDITY {validity}]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes(),
            )
            .await
            .unwrap();
        if validity != stored {
            return;
        }
        let tag = tagged_command(&mut server, &format!("UID FETCH {uid} (UID BODY.PEEK[])")).await;
        if released.await.is_err() {
            return;
        }
        let raw = raw.as_ref();
        let mut reply =
            format!("{updates}* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n", raw.len()).into_bytes();
        reply.extend_from_slice(raw);
        reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
        let _ = server.get_mut().write_all(&reply).await;
    });
    let login = ImapLogin {
        host: "imap.example.test".into(),
        port: 993,
        tls: crate::accounts::types::TlsMode::Implicit,
        username: "fixture".into(),
        credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    };
    let session = imap::test_body_session(Box::new(client), &login)
        .await
        .unwrap();
    (session, release, server)
}

pub(crate) const RAW: &[u8] =
    b"From: fixture@example.test\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nsynthetic body";

async fn finished(job: JoinHandle<Result<EmailDetail, AppError>>) -> Result<EmailDetail, AppError> {
    timeout(Duration::from_secs(3), job).await.unwrap().unwrap()
}

pub(crate) async fn connection(
    fixture: &mut Fixture,
) -> oneshot::Sender<Result<imap::Session, ImapError>> {
    timeout(Duration::from_secs(3), fixture.connections.recv())
        .await
        .unwrap()
        .unwrap()
}

pub(crate) async fn wait_until(mut condition: impl FnMut() -> bool) {
    timeout(Duration::from_secs(3), async {
        while !condition() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

fn state(fixture: &Fixture, index: usize) -> BodyState {
    fixture
        .service
        .lock()
        .unwrap()
        .get_email(&fixture.messages[index])
        .unwrap()
        .summary
        .body_state
}

fn assert_ready(detail: &EmailDetail) {
    assert_eq!(detail.summary.body_state, BodyState::Ready);
    assert_eq!(
        detail.body.as_ref().unwrap().text.as_deref(),
        Some("synthetic body")
    );
    assert_eq!(detail.summary.preview, "synthetic body");
    assert!(!detail.summary.is_read);
    assert_eq!(detail.body_failure, None);
}

#[tokio::test]
async fn marking_read_during_body_fetch_keeps_the_body_and_read_state() {
    let mut fixture = fixture(&[None]);
    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (session, release, server) =
        session_with_updates(1, 7, 7, RAW, "* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n").await;
    assert!(request.send(Ok(session)).is_ok());
    let id = &fixture.messages[0];
    fixture
        .service
        .lock()
        .unwrap()
        .set_message_flag(id, crate::storage::Flag::Seen, true)
        .unwrap();
    release.send(()).unwrap();
    let detail = finished(job).await.unwrap();
    server.await.unwrap();
    assert_eq!(detail.summary.body_state, BodyState::Ready);
    assert_eq!(detail.body_failure, None);
    let cached = fixture.service.lock().unwrap().get_email(id).unwrap();
    assert!(cached.summary.is_read);
    assert_eq!(cached.body.unwrap().text.as_deref(), Some("synthetic body"));
}

#[tokio::test]
async fn concurrent_requests_share_one_download_and_canceling_one_waiter_is_safe() {
    let mut fixture = fixture(&[None]);
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(session)).is_ok());
    let second = fetch(&fixture, 0);
    wait_until(|| {
        fixture
            .manager
            .shared
            .flights
            .lock()
            .unwrap()
            .messages
            .values()
            .any(|flight| flight.result.receiver_count() == 2)
    })
    .await;
    first.abort();
    wait_until(|| {
        fixture
            .manager
            .shared
            .flights
            .lock()
            .unwrap()
            .messages
            .values()
            .any(|flight| flight.result.receiver_count() == 1)
    })
    .await;
    assert!(fixture.connections.try_recv().is_err());
    release.send(()).unwrap();
    assert_ready(&finished(second).await.unwrap());
    server.await.unwrap();
    assert_ready(
        &fixture
            .manager
            .fetch(fixture.messages[0].clone())
            .await
            .unwrap(),
    );
    assert!(fixture.connections.try_recv().is_err());
}

#[tokio::test]
async fn one_account_queues_bodies_while_another_account_can_download() {
    let mut fixture = fixture(&[None, None]);
    let (other, other_message) = {
        let mut service = fixture.service.lock().unwrap();
        let other = create_account(&mut service, "second");
        let (_, messages) = seed(&mut service, &other, &[None]);
        (other, messages[0].clone())
    };
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (first_session, first_release, first_server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(first_session)).is_ok());
    let second = fetch(&fixture, 1);
    wait_until(|| state(&fixture, 1) == BodyState::Fetching).await;
    let other_manager = fixture.manager.clone();
    let third = tokio::spawn(async move { other_manager.fetch(other_message).await });
    let other_request = connection(&mut fixture).await;
    let (other_session, other_release, other_server) = session(1, 7, RAW).await;
    assert!(other_request.send(Ok(other_session)).is_ok());
    other_release.send(()).unwrap();
    let other_result = finished(third).await.unwrap();
    assert_eq!(other_result.summary.account_id, other.id);
    assert_ready(&other_result);
    assert!(!first.is_finished());
    assert!(!second.is_finished());
    assert!(fixture.connections.try_recv().is_err());
    first_release.send(()).unwrap();
    assert_ready(&finished(first).await.unwrap());
    let request = connection(&mut fixture).await;
    let (second_session, second_release, second_server) = session(2, 7, RAW).await;
    assert!(request.send(Ok(second_session)).is_ok());
    second_release.send(()).unwrap();
    assert_ready(&finished(second).await.unwrap());
    first_server.await.unwrap();
    second_server.await.unwrap();
    other_server.await.unwrap();
}

#[tokio::test]
async fn account_removal_settles_pending_bodies_and_rejects_late_completion() {
    let mut fixture = fixture(&[None]);
    let pending = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let token = fixture
        .manager
        .shared
        .flights
        .lock()
        .unwrap()
        .messages
        .get(&fixture.messages[0])
        .unwrap()
        .token
        .clone();
    {
        let mut service = fixture.service.lock().unwrap();
        service
            .remove(crate::RemoveAccountRequest {
                account_id: fixture.account.id.clone(),
                expected_revision: fixture.account.revision,
                confirm_authoritative_destroy: false,
            })
            .unwrap();
        fixture.manager.retire(&fixture.account.id);
    }
    assert_eq!(
        finished(pending).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(request.send(Err(ImapError::Timeout)).is_err());
    assert_eq!(
        match fail(&fixture.manager.shared, &token, BodyFailureCode::Network).await {
            FlightOutcome::Err(error) => error.code,
            _ => panic!("expected stale failure"),
        },
        ErrorCode::NotFound
    );
    complete(
        &fixture.manager.shared,
        &token,
        FlightOutcome::Err(internal()),
    );
    assert_eq!(
        fixture
            .manager
            .fetch(fixture.messages[0].clone())
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert!(fixture.connections.try_recv().is_err());
}

#[tokio::test]
async fn restart_settles_waiters_and_old_completion_cannot_replace_new_body() {
    let mut fixture = fixture(&[None]);
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (old_session, old_release, old_server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(old_session)).is_ok());
    let token = fixture
        .manager
        .shared
        .flights
        .lock()
        .unwrap()
        .messages
        .get(&fixture.messages[0])
        .unwrap()
        .token
        .clone();
    {
        let mut service = fixture.service.lock().unwrap();
        fixture
            .manager
            .restart(&fixture.account.id, &mut service)
            .unwrap();
    }
    assert_eq!(finished(first).await.unwrap_err().code, ErrorCode::Conflict);
    assert_eq!(state(&fixture, 0), BodyState::Missing);
    let replacement = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (new_session, new_release, new_server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(new_session)).is_ok());
    new_release.send(()).unwrap();
    assert_ready(&finished(replacement).await.unwrap());
    // Represents a previously queued blocking continuation that outlived its
    // async worker: the generation check must reject its failure/commit action.
    assert_eq!(
        match fail(&fixture.manager.shared, &token, BodyFailureCode::Network).await {
            FlightOutcome::Err(error) => error.code,
            _ => panic!("expected stale failure"),
        },
        ErrorCode::NotFound
    );
    complete(
        &fixture.manager.shared,
        &token,
        FlightOutcome::Err(internal()),
    );
    assert_eq!(state(&fixture, 0), BodyState::Ready);
    drop(old_release);
    old_server.abort();
    new_server.await.unwrap();
}

/// A message above the whole-message bound is still readable on IMAP: the
/// reader asks for `BODYSTRUCTURE`, keeps the text parts and defers the large
/// attachment as a stub instead of downloading (and refusing) the whole MIME.
#[tokio::test]
async fn oversize_message_is_read_through_a_body_structure_partial_plan() {
    let mut fixture = fixture(&[Some(u32::try_from(MAX_MESSAGE_BYTES + 1).unwrap())]);
    read_large_text(&mut fixture).await;
}

#[tokio::test]
async fn foreground_partial_read_preempts_full_offline_and_allows_it_to_resume() {
    let mut f = fixture(&[Some(300 * 1024)]);
    f.service
        .lock()
        .unwrap()
        .set_folder_preferences(&crate::mail::FolderPreferencePatch {
            folder_id: f.target.folder_id.clone(),
            keep_offline: Some(true),
            ..Default::default()
        })
        .unwrap();
    let offline = || ReadMode::Offline { pin: true };
    let (first, _) = f
        .manager
        .register(f.messages[0].clone(), offline(), Instant::now())
        .await
        .unwrap()
        .unwrap();
    let interrupted = connection(&mut f).await;
    read_large_text(&mut f).await;
    assert!(interrupted.is_closed());
    assert!(
        matches!(wait_for_body(first).await,FlightOutcome::Err(e) if e.code == ErrorCode::Conflict)
    );
    let (resume, _) = f
        .manager
        .register(f.messages[0].clone(), offline(), Instant::now())
        .await
        .unwrap()
        .unwrap();
    let request = connection(&mut f).await;
    let (client, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(client)).is_ok());
    release.send(()).unwrap();
    assert!(matches!(wait_for_body(resume).await, FlightOutcome::Ready));
    server.await.unwrap();
    let service = f.service.lock().unwrap();
    assert!(
        !service
            .body_is_partial(&service.body_identity(&f.messages[0]).unwrap())
            .unwrap()
    );
}

async fn read_large_text(fixture: &mut Fixture) {
    // Above the 100 MiB bound on its own: the full MIME can never be downloaded.
    const ATTACHMENT_OCTETS: u64 = 150 * 1024 * 1024;
    const HEADER: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <oversize@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n";
    let structure = format!(
        "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 13 1 NIL NIL NIL)(\"APPLICATION\" \"PDF\" (\"NAME\" \"big.pdf\") NIL NIL \"BASE64\" {ATTACHMENT_OCTETS} NIL (\"ATTACHMENT\" (\"FILENAME\" \"big.pdf\")) NIL)\"MIXED\" (\"BOUNDARY\" \"outer\") NIL NIL)"
    );
    let job = fetch(fixture, 0);
    let request = connection(fixture).await;

    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        for (verb, reply) in [
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "EXAMINE",
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
            ),
        ] {
            let line = read_command(&mut server).await.unwrap();
            assert!(line.contains(verb), "expected {verb}, got {line}");
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
        let line = read_command(&mut server).await.unwrap();
        assert!(
            line.contains("(UID BODYSTRUCTURE)"),
            "expected a BODYSTRUCTURE query, got {line}"
        );
        let tag = line.split_ascii_whitespace().next().unwrap();
        server
            .get_mut()
            .write_all(
                format!("* 1 FETCH (BODYSTRUCTURE {structure} UID 1)\r\n{tag} OK\r\n").as_bytes(),
            )
            .await
            .unwrap();
        let line = read_command(&mut server).await.unwrap();
        assert!(
            line.contains("(UID BODY.PEEK[HEADER] BODY.PEEK[1])"),
            "only the header and the text part may be fetched, got {line}"
        );
        let tag = line.split_ascii_whitespace().next().unwrap();
        let mut reply =
            format!("* 1 FETCH (UID 1 BODY[HEADER] {{{}}}\r\n", HEADER.len()).into_bytes();
        reply.extend_from_slice(HEADER);
        reply.extend_from_slice(
            format!(" BODY[1] {{14}}\r\nsynthetic body)\r\n{tag} OK\r\n").as_bytes(),
        );
        server.get_mut().write_all(&reply).await.unwrap();
    });

    let session = imap::test_body_session(
        Box::new(client),
        &ImapLogin {
            host: "imap.example.test".into(),
            port: 993,
            tls: crate::accounts::types::TlsMode::Implicit,
            username: "fixture".into(),
            credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
                "synthetic-password".into(),
            )),
            trusted_certificate: None,
        },
    )
    .await
    .unwrap();
    assert!(request.send(Ok(session)).is_ok());
    let detail = finished(job).await.unwrap();
    peer.await.unwrap();

    assert_eq!(detail.summary.body_state, BodyState::Ready);
    assert_eq!(detail.body_failure, None);
    assert_eq!(
        detail.body.as_ref().and_then(|body| body.text.as_deref()),
        Some("synthetic body")
    );
    let attachment = detail
        .attachments
        .iter()
        .find(|attachment| attachment.filename == "big.pdf")
        .expect("deferred attachment is still listed");
    assert_eq!(attachment.size, ATTACHMENT_OCTETS * 3 / 4);
    let service = fixture.service.lock().unwrap();
    let identity = service.body_identity(&fixture.messages[0]).unwrap();
    assert!(service.body_is_partial(&identity).unwrap());
}

/// The deferred attachment of an oversize message is read on demand through
/// its own MIME section: the whole message is never downloaded.
#[tokio::test]
async fn deferred_attachment_reads_only_its_mime_section() {
    const ATTACHMENT_OCTETS: u64 = 150 * 1024 * 1024;
    const ENCODED: &[u8] = b"UERGIGRhdGE="; // base64("PDF data")
    const HEADER: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <oversize@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n";
    let structure = format!(
        "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 14 1 NIL NIL NIL)(\"APPLICATION\" \"PDF\" (\"NAME\" \"big.pdf\") NIL NIL \"BASE64\" {ATTACHMENT_OCTETS} NIL (\"ATTACHMENT\" (\"FILENAME\" \"big.pdf\")) NIL)\"MIXED\" (\"BOUNDARY\" \"outer\") NIL NIL)"
    );
    let oversize = u32::try_from(MAX_MESSAGE_BYTES + 1).unwrap();
    let mut fixture = fixture(&[Some(oversize)]);

    // 1. Opening the message caches a partial body that defers the attachment.
    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        for (verb, reply) in [
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "EXAMINE",
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
            ),
        ] {
            let line = read_command(&mut server).await.unwrap();
            assert!(line.contains(verb), "expected {verb}, got {line}");
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
        let line = read_command(&mut server).await.unwrap();
        assert!(line.contains("(UID BODYSTRUCTURE)"), "got {line}");
        let tag = line.split_ascii_whitespace().next().unwrap();
        server
            .get_mut()
            .write_all(
                format!("* 1 FETCH (BODYSTRUCTURE {structure} UID 1)\r\n{tag} OK\r\n").as_bytes(),
            )
            .await
            .unwrap();
        let line = read_command(&mut server).await.unwrap();
        assert!(
            line.contains("(UID BODY.PEEK[HEADER] BODY.PEEK[1])"),
            "got {line}"
        );
        let tag = line.split_ascii_whitespace().next().unwrap();
        let mut reply =
            format!("* 1 FETCH (UID 1 BODY[HEADER] {{{}}}\r\n", HEADER.len()).into_bytes();
        reply.extend_from_slice(HEADER);
        reply.extend_from_slice(
            format!(" BODY[1] {{14}}\r\nsynthetic body)\r\n{tag} OK\r\n").as_bytes(),
        );
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let session = imap::test_body_session(Box::new(client), &fixture_login())
        .await
        .unwrap();
    assert!(request.send(Ok(session)).is_ok());
    let detail = finished(job).await.unwrap();
    peer.await.unwrap();
    let attachment = detail
        .attachments
        .iter()
        .find(|attachment| attachment.filename == "big.pdf")
        .expect("deferred attachment is listed");
    let part_index =
        crate::app::attachment_part_index(&fixture.messages[0], &attachment.id).unwrap() as usize;

    // 2. Asking for the attachment fetches only section 2 on its own.
    let manager = fixture.manager.clone();
    let email_id = fixture.messages[0].clone();
    let read = tokio::spawn(async move {
        manager
            .fetch_deferred_attachment(email_id, part_index)
            .await
    });
    let request = connection(&mut fixture).await;
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        for (verb, reply) in [
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "EXAMINE",
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
            ),
        ] {
            let line = read_command(&mut server).await.unwrap();
            assert!(line.contains(verb), "expected {verb}, got {line}");
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
        let line = read_command(&mut server).await.unwrap();
        assert!(
            line.contains("(UID BODY.PEEK[2])"),
            "only the attachment section may be fetched, got {line}"
        );
        let tag = line.split_ascii_whitespace().next().unwrap();
        let mut reply = format!("* 1 FETCH (UID 1 BODY[2] {{{}}}\r\n", ENCODED.len()).into_bytes();
        reply.extend_from_slice(ENCODED);
        reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let session = imap::test_body_session(Box::new(client), &fixture_login())
        .await
        .unwrap();
    assert!(request.send(Ok(session)).is_ok());
    let decoded = timeout(Duration::from_secs(3), read)
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .unwrap();
    peer.await.unwrap();

    assert_eq!(decoded, b"PDF data");

    // A complete download cannot succeed above the bound: export and backup
    // treat the message as a permanent skip and keep the readable partial body.
    let outcome = timeout(
        Duration::from_secs(3),
        fixture
            .manager
            .fetch_full_outcome(fixture.messages[0].clone()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        outcome,
        FullBodyFetchOutcome::PermanentFailure(BodyFailureCode::TooLarge)
    );
    {
        let service = fixture.service.lock().unwrap();
        let identity = service.body_identity(&fixture.messages[0]).unwrap();
        assert!(service.body_is_partial(&identity).unwrap());
        assert_eq!(
            service
                .get_email(&fixture.messages[0])
                .unwrap()
                .summary
                .body_state,
            BodyState::Ready
        );
    }

    // 3. Streaming decodes the payload as the section arrives.
    let manager = fixture.manager.clone();
    let email_id = fixture.messages[0].clone();
    let stream = tokio::spawn(async move {
        let mut received = Vec::new();
        let streamed = manager
            .stream_deferred_attachment(email_id, part_index, &mut received)
            .await?;
        Ok::<_, AppError>((streamed, received))
    });
    let request = connection(&mut fixture).await;
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        for (verb, reply) in [
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "EXAMINE",
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
            ),
        ] {
            let line = read_command(&mut server).await.unwrap();
            assert!(line.contains(verb), "expected {verb}, got {line}");
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
        let line = read_command(&mut server).await.unwrap();
        assert!(line.contains("(UID BODY.PEEK[2])"), "got {line}");
        let tag = line.split_ascii_whitespace().next().unwrap();
        let mut reply = format!("* 1 FETCH (UID 1 BODY[2] {{{}}}\r\n", ENCODED.len()).into_bytes();
        reply.extend_from_slice(ENCODED);
        reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let session = imap::test_body_session(Box::new(client), &fixture_login())
        .await
        .unwrap();
    assert!(request.send(Ok(session)).is_ok());
    let (streamed, received) = timeout(Duration::from_secs(3), stream)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    peer.await.unwrap();
    assert!(streamed);
    assert_eq!(received, b"PDF data");
}

/// A streaming deferred-attachment download may retry transient connect errors
/// before any bytes reach the sink, but once any decoded bytes have been
/// emitted it must abort immediately instead of re-fetching from byte 0 and
/// appending duplicate bytes.
#[tokio::test]
async fn stream_deferred_attachment_does_not_retry_after_emitting_bytes_but_retries_connect_errors()
{
    const ATTACHMENT_OCTETS: u64 = 150 * 1024 * 1024;
    const ENCODED: &[u8] = b"UERGIGRhdGE="; // base64("PDF data")
    const HEADER: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <stream-retry@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n";
    let structure = format!(
        "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 14 1 NIL NIL NIL)(\"APPLICATION\" \"PDF\" (\"NAME\" \"big.pdf\") NIL NIL \"BASE64\" {ATTACHMENT_OCTETS} NIL (\"ATTACHMENT\" (\"FILENAME\" \"big.pdf\")) NIL)\"MIXED\" (\"BOUNDARY\" \"outer\") NIL NIL)"
    );
    let oversize = u32::try_from(MAX_MESSAGE_BYTES + 1).unwrap();
    let mut fixture = fixture(&[Some(oversize)]);

    // Seed partial cached body first.
    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        for (verb, reply) in [
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "EXAMINE",
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
            ),
        ] {
            let line = read_command(&mut server).await.unwrap();
            assert!(line.contains(verb), "expected {verb}, got {line}");
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
        let line = read_command(&mut server).await.unwrap();
        assert!(line.contains("(UID BODYSTRUCTURE)"), "got {line}");
        let tag = line.split_ascii_whitespace().next().unwrap();
        server
            .get_mut()
            .write_all(
                format!("* 1 FETCH (BODYSTRUCTURE {structure} UID 1)\r\n{tag} OK\r\n").as_bytes(),
            )
            .await
            .unwrap();
        let line = read_command(&mut server).await.unwrap();
        assert!(
            line.contains("(UID BODY.PEEK[HEADER] BODY.PEEK[1])"),
            "got {line}"
        );
        let tag = line.split_ascii_whitespace().next().unwrap();
        let mut reply =
            format!("* 1 FETCH (UID 1 BODY[HEADER] {{{}}}\r\n", HEADER.len()).into_bytes();
        reply.extend_from_slice(HEADER);
        reply.extend_from_slice(
            format!(" BODY[1] {{14}}\r\nsynthetic body)\r\n{tag} OK\r\n").as_bytes(),
        );
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let session = imap::test_body_session(Box::new(client), &fixture_login())
        .await
        .unwrap();
    assert!(request.send(Ok(session)).is_ok());
    let detail = finished(job).await.unwrap();
    peer.await.unwrap();
    let attachment = detail
        .attachments
        .iter()
        .find(|a| a.filename == "big.pdf")
        .unwrap();
    let part_index =
        crate::app::attachment_part_index(&fixture.messages[0], &attachment.id).unwrap() as usize;

    // 1. Pre-emission connect failure retries and succeeds cleanly.
    let manager = fixture.manager.clone();
    let email_id = fixture.messages[0].clone();
    let retry_ok = tokio::spawn(async move {
        let mut received = Vec::new();
        let streamed = manager
            .stream_deferred_attachment(email_id, part_index, &mut received)
            .await?;
        Ok::<_, AppError>((streamed, received))
    });
    assert!(
        connection(&mut fixture)
            .await
            .send(Err(ImapError::Timeout))
            .is_ok()
    );
    let request = connection(&mut fixture).await;
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        for (_verb, reply) in [
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "EXAMINE",
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
            ),
        ] {
            let line = read_command(&mut server).await.unwrap();
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
        let line = read_command(&mut server).await.unwrap();
        let tag = line.split_ascii_whitespace().next().unwrap();
        let mut reply = format!("* 1 FETCH (UID 1 BODY[2] {{{}}}\r\n", ENCODED.len()).into_bytes();
        reply.extend_from_slice(ENCODED);
        reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let session = imap::test_body_session(Box::new(client), &fixture_login())
        .await
        .unwrap();
    assert!(request.send(Ok(session)).is_ok());
    let (streamed, received) = timeout(Duration::from_secs(3), retry_ok)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    peer.await.unwrap();
    assert!(streamed);
    assert_eq!(received, b"PDF data");

    // 2. Mid-literal EOF after first decoded bytes reach the sink must NOT retry.
    let emitted = Arc::new(Mutex::new(Vec::new()));
    let emitted_sink = emitted.clone();
    struct RecordingSink(Arc<Mutex<Vec<u8>>>);
    impl crate::app::AttachmentSink for RecordingSink {
        fn on_chunk<'a>(
            &'a mut self,
            chunk: &'a [u8],
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AppError>> + Send + 'a>>
        {
            self.0.lock().unwrap().extend_from_slice(chunk);
            Box::pin(std::future::ready(Ok(())))
        }
    }
    let manager = fixture.manager.clone();
    let email_id = fixture.messages[0].clone();
    let mid_drop = tokio::spawn(async move {
        let mut sink = RecordingSink(emitted_sink);
        manager
            .stream_deferred_attachment(email_id, part_index, &mut sink)
            .await
    });
    let request = connection(&mut fixture).await;
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        for (_verb, reply) in [
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "EXAMINE",
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
            ),
        ] {
            let line = read_command(&mut server).await.unwrap();
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
        let line = read_command(&mut server).await.unwrap();
        assert!(line.contains("(UID BODY.PEEK[2])"), "got {line}");
        // Declare 12 bytes, send only the first 4 ("UERG" -> "PDF"), then drop socket.
        server
            .get_mut()
            .write_all(b"* 1 FETCH (UID 1 BODY[2] {12}\r\nUERG")
            .await
            .unwrap();
    });
    let session = imap::test_body_session(Box::new(client), &fixture_login())
        .await
        .unwrap();
    assert!(request.send(Ok(session)).is_ok());
    let err = timeout(Duration::from_secs(3), mid_drop)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    peer.await.unwrap();
    assert_eq!(err.code, ErrorCode::BodyFetchFailed);
    // Only the initial chunk arrived; no second retry connection was requested.
    assert_eq!(*emitted.lock().unwrap(), b"PDF");
    assert!(fixture.connections.try_recv().is_err());
}

/// An oversize IMAP message that cannot produce a BODYSTRUCTURE partial plan
/// (for example a single oversize text body or encrypted payload) fails with
/// terminal `tooLarge` without sending `BODY.PEEK[]` and never retries on reopen.
#[tokio::test]
async fn unpartializable_oversize_imap_message_fails_terminally_without_retrying() {
    let oversize = u32::try_from(MAX_MESSAGE_BYTES + 1).unwrap();
    let mut fixture = fixture(&[Some(oversize)]);
    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        for (_verb, reply) in [
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "EXAMINE",
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
            ),
        ] {
            let line = read_command(&mut server).await.unwrap();
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
        let line = read_command(&mut server).await.unwrap();
        assert!(line.contains("(UID BODYSTRUCTURE)"), "got {line}");
        let tag = line.split_ascii_whitespace().next().unwrap();
        // Single oversize text leaf: no deferrable attachment, cannot be partially planned.
        server
            .get_mut()
            .write_all(
                format!(
                    "* 1 FETCH (BODYSTRUCTURE (\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" {oversize} 1000 NIL NIL NIL) UID 1)\r\n{tag} OK\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        // Full BODY.PEEK[] must NOT be sent; client closes/drops after local size check.
    });
    let session = imap::test_body_session(Box::new(client), &fixture_login())
        .await
        .unwrap();
    assert!(request.send(Ok(session)).is_ok());
    let detail = finished(job).await.unwrap();
    peer.await.unwrap();
    assert_eq!(detail.summary.body_state, BodyState::Failed);
    assert_eq!(detail.body_failure, Some(BodyFailureCode::TooLarge));

    // Re-opening must not enter a retry loop or open another connection.
    let second = finished(fetch(&fixture, 0)).await.unwrap();
    assert_eq!(second.summary.body_state, BodyState::Failed);
    assert_eq!(second.body_failure, Some(BodyFailureCode::TooLarge));
    assert!(fixture.connections.try_recv().is_err());
}

/// Background full/offline fetches on an unopened oversize IMAP message must
/// skip full download without poisoning `body_state = 'failed'`, so opening
/// the message later still reads it via its BODYSTRUCTURE partial plan.
#[tokio::test]
async fn full_or_offline_fetch_skips_unopened_oversize_imap_message_without_blocking_partial_read()
{
    const ATTACHMENT_OCTETS: u64 = 150 * 1024 * 1024;
    const HEADER: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <offline-oversize@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n";
    let structure = format!(
        "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 14 1 NIL NIL NIL)(\"APPLICATION\" \"PDF\" (\"NAME\" \"big.pdf\") NIL NIL \"BASE64\" {ATTACHMENT_OCTETS} NIL (\"ATTACHMENT\" (\"FILENAME\" \"big.pdf\")) NIL)\"MIXED\" (\"BOUNDARY\" \"outer\") NIL NIL)"
    );
    let oversize = u32::try_from(MAX_MESSAGE_BYTES + 1).unwrap();
    let mut fixture = fixture(&[Some(oversize)]);

    // 1. Full fetch (e.g., folder export) on an unopened oversize IMAP message skips without
    // opening a connection and keeps `body_state = 'missing'`.
    let full = timeout(
        Duration::from_secs(3),
        fixture
            .manager
            .fetch_full_outcome(fixture.messages[0].clone()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        full,
        FullBodyFetchOutcome::PermanentFailure(BodyFailureCode::TooLarge)
    );
    assert!(fixture.connections.try_recv().is_err());
    assert_eq!(
        fixture
            .service
            .lock()
            .unwrap()
            .get_email(&fixture.messages[0])
            .unwrap()
            .summary
            .body_state,
        BodyState::Missing
    );

    // 2. Enabling keep_offline and running offline download marks `offline_failure = 'tooLarge'`
    // while keeping `body_state = 'missing'` and skipping on subsequent offline candidate queries.
    {
        let mut service = fixture.service.lock().unwrap();
        service
            .set_folder_preferences(&crate::mail::FolderPreferencePatch {
                folder_id: fixture.target.folder_id.clone(),
                keep_offline: Some(true),
                ..Default::default()
            })
            .unwrap();
    }
    let offline = timeout(
        Duration::from_secs(3),
        fixture
            .manager
            .fetch_with_mode(fixture.messages[0].clone(), ReadMode::Offline { pin: true }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(offline.summary.body_state, BodyState::Missing);
    assert_eq!(offline.body_failure, None);
    assert!(fixture.connections.try_recv().is_err());
    {
        let service = fixture.service.lock().unwrap();
        let spec = service
            .offline_folder_spec(&fixture.target.folder_id)
            .unwrap()
            .unwrap();
        assert!(
            service
                .offline_pending_candidates_scoped(&spec, 10)
                .unwrap()
                .is_empty()
        );
    }

    // 3. Foreground opening afterwards still succeeds via BODYSTRUCTURE partial plan, and
    // preserves `offline_failure = 'tooLarge'` so the offline worker stays quiet.
    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        for (_verb, reply) in [
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "EXAMINE",
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
            ),
        ] {
            let line = read_command(&mut server).await.unwrap();
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
        let line = read_command(&mut server).await.unwrap();
        let tag = line.split_ascii_whitespace().next().unwrap();
        server
            .get_mut()
            .write_all(
                format!("* 1 FETCH (BODYSTRUCTURE {structure} UID 1)\r\n{tag} OK\r\n").as_bytes(),
            )
            .await
            .unwrap();
        let line = read_command(&mut server).await.unwrap();
        let tag = line.split_ascii_whitespace().next().unwrap();
        let mut reply =
            format!("* 1 FETCH (UID 1 BODY[HEADER] {{{}}}\r\n", HEADER.len()).into_bytes();
        reply.extend_from_slice(HEADER);
        reply.extend_from_slice(
            format!(" BODY[1] {{14}}\r\nsynthetic body)\r\n{tag} OK\r\n").as_bytes(),
        );
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let session = imap::test_body_session(Box::new(client), &fixture_login())
        .await
        .unwrap();
    assert!(request.send(Ok(session)).is_ok());
    let detail = finished(job).await.unwrap();
    peer.await.unwrap();
    assert_eq!(detail.summary.body_state, BodyState::Ready);
    assert_eq!(
        detail.body.as_ref().and_then(|b| b.text.as_deref()),
        Some("synthetic body")
    );
    {
        let service = fixture.service.lock().unwrap();
        let spec = service
            .offline_folder_spec(&fixture.target.folder_id)
            .unwrap()
            .unwrap();
        assert!(
            service
                .offline_pending_candidates_scoped(&spec, 10)
                .unwrap()
                .is_empty()
        );
    }
}

/// When a foreground open joins an in-flight `Full` flight on an unopened
/// oversize IMAP message, `register` must mark it `joined` so `fetch_with_mode`
/// loops once and launches its BODYSTRUCTURE partial read instead of returning `Missing`.
#[tokio::test]
async fn foreground_joining_inflight_full_flight_on_unopened_oversize_imap_retries_partial_read() {
    const ATTACHMENT_OCTETS: u64 = 150 * 1024 * 1024;
    const HEADER: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <join-oversize@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n";
    let structure = format!(
        "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 14 1 NIL NIL NIL)(\"APPLICATION\" \"PDF\" (\"NAME\" \"big.pdf\") NIL NIL \"BASE64\" {ATTACHMENT_OCTETS} NIL (\"ATTACHMENT\" (\"FILENAME\" \"big.pdf\")) NIL)\"MIXED\" (\"BOUNDARY\" \"outer\") NIL NIL)"
    );
    let oversize = u32::try_from(MAX_MESSAGE_BYTES + 1).unwrap();
    let mut fixture = fixture(&[Some(oversize)]);

    // Hold the account gate so the `Full` flight stays registered in `flights.messages`
    // until our foreground `fetch` joins it.
    let gate = fixture
        .manager
        .shared
        .flights
        .lock()
        .unwrap()
        .account_gate(&fixture.account.id);
    let permit = gate.acquire_owned().await.unwrap();

    let full_manager = fixture.manager.clone();
    let full_id = fixture.messages[0].clone();
    let full_job = tokio::spawn(async move { full_manager.fetch_full_outcome(full_id).await });

    // Wait until the `Full` flight is registered in `flights.messages`.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if fixture
            .manager
            .shared
            .flights
            .lock()
            .unwrap()
            .messages
            .contains_key(&fixture.messages[0])
        {
            break;
        }
        assert!(Instant::now() < deadline, "full flight did not register");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // Start foreground open while `Full` is in-flight; it joins the `Full` flight.
    let fg_job = fetch(&fixture, 0);
    // Let foreground subscribe to the in-flight `Full` channel before releasing the gate.
    tokio::time::sleep(Duration::from_millis(20)).await;
    drop(permit);

    assert_eq!(
        timeout(Duration::from_secs(3), full_job)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        FullBodyFetchOutcome::PermanentFailure(BodyFailureCode::TooLarge)
    );

    // Foreground must loop on `PreservedFailure(TooLarge)` and launch BODYSTRUCTURE partial read.
    let request = connection(&mut fixture).await;
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        for (_verb, reply) in [
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "EXAMINE",
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
            ),
        ] {
            let line = read_command(&mut server).await.unwrap();
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
        let line = read_command(&mut server).await.unwrap();
        let tag = line.split_ascii_whitespace().next().unwrap();
        server
            .get_mut()
            .write_all(
                format!("* 1 FETCH (BODYSTRUCTURE {structure} UID 1)\r\n{tag} OK\r\n").as_bytes(),
            )
            .await
            .unwrap();
        let line = read_command(&mut server).await.unwrap();
        let tag = line.split_ascii_whitespace().next().unwrap();
        let mut reply =
            format!("* 1 FETCH (UID 1 BODY[HEADER] {{{}}}\r\n", HEADER.len()).into_bytes();
        reply.extend_from_slice(HEADER);
        reply.extend_from_slice(
            format!(" BODY[1] {{14}}\r\nsynthetic body)\r\n{tag} OK\r\n").as_bytes(),
        );
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let session = imap::test_body_session(Box::new(client), &fixture_login())
        .await
        .unwrap();
    assert!(request.send(Ok(session)).is_ok());
    let detail = finished(fg_job).await.unwrap();
    peer.await.unwrap();
    assert_eq!(detail.summary.body_state, BodyState::Ready);
    assert_eq!(
        detail.body.as_ref().and_then(|b| b.text.as_deref()),
        Some("synthetic body")
    );
}

fn fixture_login() -> ImapLogin {
    ImapLogin {
        host: "imap.example.test".into(),
        port: 993,
        tls: crate::accounts::types::TlsMode::Implicit,
        username: "fixture".into(),
        credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    }
}

#[tokio::test]
async fn connection_failures_persist_only_controlled_codes_and_retry_can_succeed() {
    let mut fixture = fixture(&[None, None]);
    for (error, expected, retry) in [
        (
            ImapError::Authentication("private-marker".into()),
            BodyFailureCode::Authentication,
            false,
        ),
        (
            ImapError::Net(crate::net::NetError::Tls(
                "no TLS parameters in common with the server".into(),
            )),
            BodyFailureCode::Network,
            false,
        ),
        (
            ImapError::Net(crate::net::NetError::Connect("private-marker".into())),
            BodyFailureCode::Network,
            true,
        ),
        (
            ImapError::Protocol("private-marker".into()),
            BodyFailureCode::Protocol,
            true,
        ),
        (ImapError::Timeout, BodyFailureCode::Network, true),
    ] {
        let job = fetch(&fixture, 0);
        let tries = if retry { 3 } else { 1 };
        for attempt in 0..tries {
            assert!(
                connection(&mut fixture)
                    .await
                    .send(Err(error.clone()))
                    .is_ok()
            );
            if attempt + 1 < tries {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }
        let result = finished(job).await.unwrap();
        assert_eq!(result.summary.body_state, BodyState::Failed);
        assert_eq!(result.body_failure, Some(expected));
        assert!(
            !serde_json::to_string(&result)
                .unwrap()
                .contains("private-marker")
        );
    }
    // Permanent failures (`tooLarge`) never open a retry connection.
    let oversize_job = fetch(&fixture, 1);
    assert!(
        connection(&mut fixture)
            .await
            .send(Err(ImapError::TooLarge))
            .is_ok()
    );
    let oversize = finished(oversize_job).await.unwrap();
    assert_eq!(oversize.summary.body_state, BodyState::Failed);
    assert_eq!(oversize.body_failure, Some(BodyFailureCode::TooLarge));
    let no_retry = finished(fetch(&fixture, 1)).await.unwrap();
    assert_eq!(no_retry.body_failure, Some(BodyFailureCode::TooLarge));
    assert!(fixture.connections.try_recv().is_err());

    {
        let events = fixture.diagnostics.lock().unwrap();
        assert!(events.iter().any(|event| matches!(
            event,
            crate::diagnostics::DiagnosticEvent::BodyFetch {
                outcome: BodyFetchOutcome::Failed,
                attempts: 3,
                failure: Some(BodyFailureCode::Network),
                ..
            }
        )));
    }

    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(job).await.unwrap());
    server.await.unwrap();
}

#[tokio::test]
async fn uidvalidity_mismatch_is_stale_and_sends_no_body_fetch() {
    let mut fixture = fixture(&[None]);
    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (session, release, server) = session(1, 999, RAW).await;
    assert!(request.send(Ok(session)).is_ok());
    let result = finished(job).await.unwrap();
    assert_eq!(result.summary.body_state, BodyState::Failed);
    assert_eq!(result.body_failure, Some(BodyFailureCode::Stale));
    drop(release);
    server.await.unwrap();
}

#[tokio::test]
async fn deleted_message_is_hidden_and_late_body_cannot_be_committed() {
    let mut fixture = fixture(&[None]);
    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(session)).is_ok());
    fixture
        .service
        .lock()
        .unwrap()
        .mark_deleted(&fixture.target, &[1])
        .unwrap();
    release.send(()).unwrap();
    assert_eq!(finished(job).await.unwrap_err().code, ErrorCode::NotFound);
    assert_eq!(
        fixture
            .manager
            .fetch(fixture.messages[0].clone())
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert!(fixture.connections.try_recv().is_err());
    server.await.unwrap();
}

#[tokio::test]
async fn protocol_read_of_missing_body_never_starts_a_download() {
    let mut fixture = fixture(&[None]);
    assert_eq!(
        fixture
            .manager
            .refresh(fixture.messages[0].clone())
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(state(&fixture, 0), BodyState::Missing);
    assert!(fixture.connections.try_recv().is_err());
}

#[tokio::test]
async fn account_revision_change_restarts_old_work_without_reusing_its_session() {
    let mut fixture = fixture(&[None]);
    let first = fetch(&fixture, 0);
    let old_request = connection(&mut fixture).await;
    let old_token = fixture
        .manager
        .shared
        .flights
        .lock()
        .unwrap()
        .messages
        .get(&fixture.messages[0])
        .unwrap()
        .token
        .clone();
    let updated = {
        let mut service = fixture.service.lock().unwrap();
        let mut value = config(json!({"kind":"direct"}));
        value["emailAddress"] = json!("first@example.test");
        value["imap"]["username"] = json!("first");
        value["smtp"]["host"] = json!("updated-smtp.example.test");
        value["authentication"]["password"] = json!({"action":"keep"});
        let updated = service
            .update_connection(connection_update(
                &fixture.account.id,
                fixture.account.revision,
                value,
            ))
            .unwrap();
        fixture
            .manager
            .restart(&fixture.account.id, &mut service)
            .unwrap();
        updated
    };
    assert_eq!(updated.mailbox_source_id, fixture.account.mailbox_source_id);
    assert!(updated.revision > fixture.account.revision);
    assert_eq!(finished(first).await.unwrap_err().code, ErrorCode::Conflict);
    assert_eq!(state(&fixture, 0), BodyState::Missing);
    assert!(old_request.send(Err(ImapError::Timeout)).is_err());
    let new_job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (new_session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(new_session)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(new_job).await.unwrap());
    assert_eq!(
        match fail(
            &fixture.manager.shared,
            &old_token,
            BodyFailureCode::ProviderPolicy,
        )
        .await
        {
            FlightOutcome::Err(error) => error.code,
            _ => panic!("expected stale failure"),
        },
        ErrorCode::NotFound
    );
    assert_eq!(state(&fixture, 0), BodyState::Ready);
    server.await.unwrap();
}

#[tokio::test]
async fn a_folder_becoming_noselect_hides_pending_body_and_rejects_late_commit() {
    let mut fixture = fixture(&[None]);
    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(session)).is_ok());
    fixture
        .service
        .lock()
        .unwrap()
        .store_folders(
            &fixture.account.id,
            &fixture.account.mailbox_source_id,
            &[FolderRecord {
                remote_name: "INBOX".into(),
                parent_remote_name: None,
                name: "INBOX".into(),
                delimiter: Some("/".into()),
                role: FolderRole::Other,
                selectable: false,
                attributes: vec!["\\Noselect".into()],
                status: None,
            }],
        )
        .unwrap();
    release.send(()).unwrap();
    assert_eq!(finished(job).await.unwrap_err().code, ErrorCode::NotFound);
    assert_eq!(
        fixture
            .manager
            .fetch(fixture.messages[0].clone())
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert!(fixture.connections.try_recv().is_err());
    server.await.unwrap();
}

#[tokio::test]
async fn transaction_failure_records_storage_failure_and_keeps_no_ready_body() {
    let mut fixture = fixture(&[None]);
    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let db = rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_ready BEFORE UPDATE OF body_state ON messages
        WHEN NEW.body_state = 'ready' BEGIN SELECT RAISE(ABORT, 'synthetic write failure'); END;",
    )
    .unwrap();
    let (session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    let result = finished(job).await.unwrap();
    assert_eq!(result.summary.body_state, BodyState::Failed);
    assert_eq!(result.body_failure, Some(BodyFailureCode::Storage));
    assert!(result.body.is_none());
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM message_bodies", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    server.await.unwrap();
}

#[tokio::test]
async fn an_unwritable_failure_state_returns_storage_error_instead_of_claiming_success() {
    let mut fixture = fixture(&[None]);
    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let db = rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_failure BEFORE UPDATE OF body_state ON messages
        BEGIN SELECT RAISE(ABORT, 'synthetic write failure'); END;",
    )
    .unwrap();
    assert!(
        request
            .send(Err(ImapError::Authentication("rejected".into())))
            .is_ok()
    );
    assert_eq!(
        finished(job).await.unwrap_err().code,
        ErrorCode::StorageUnavailable
    );
    assert_eq!(state(&fixture, 0), BodyState::Fetching);
    assert!(
        fixture
            .manager
            .shared
            .flights
            .lock()
            .unwrap()
            .messages
            .is_empty()
    );
}

#[tokio::test]
async fn cached_body_can_rebuild_its_sanitizer_offline_without_any_connection() {
    let mut fixture = fixture(&[None]);
    let job = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(job).await.unwrap());
    server.await.unwrap();
    let db = rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
    db.execute(
        "UPDATE message_bodies SET sanitizer_version=0, plain_text='old output'",
        [],
    )
    .unwrap();
    fixture
        .manager
        .refresh(fixture.messages[0].clone())
        .await
        .unwrap();
    assert_ready(
        &fixture
            .service
            .lock()
            .unwrap()
            .get_email(&fixture.messages[0])
            .unwrap(),
    );
    assert_eq!(
        db.query_row("SELECT sanitizer_version FROM message_bodies", [], |row| {
            row.get::<_, u32>(0)
        })
        .unwrap(),
        SANITIZER_VERSION
    );
    assert!(fixture.connections.try_recv().is_err());
}

#[tokio::test]
async fn local_sanitizer_rebuild_does_not_wait_for_account_network_download() {
    let mut fixture = fixture(&[None, None]);
    let initial = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (ready, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(ready)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(initial).await.unwrap());
    server.await.unwrap();

    let db = rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
    db.execute(
        "UPDATE message_bodies SET sanitizer_version = 0, plain_text = 'old output'",
        [],
    )
    .unwrap();

    // Hold the account's single network download permit open on message 1.
    let slow_network = fetch(&fixture, 1);
    let pending_conn = connection(&mut fixture).await;

    tokio::time::timeout(
        Duration::from_secs(1),
        fixture.manager.refresh(fixture.messages[0].clone()),
    )
    .await
    .expect("local sanitizer rebuild should not wait behind a network download")
    .unwrap();
    assert_eq!(
        db.query_row(
            "SELECT sanitizer_version FROM message_bodies WHERE message_id = ?1",
            [&fixture.messages[0]],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        SANITIZER_VERSION
    );
    assert!(fixture.connections.try_recv().is_err());

    let (second_session, release_second, second_server) = session(2, 7, RAW).await;
    assert!(pending_conn.send(Ok(second_session)).is_ok());
    release_second.send(()).unwrap();
    assert_ready(&finished(slow_network).await.unwrap());
    second_server.await.unwrap();
}

#[tokio::test]
async fn provider_policy_preserves_cached_mail_and_only_an_explicit_body_retry_reconnects() {
    let mut fixture = fixture(&[None, None]);
    let cached = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (ready, release, peer) = session(1, 7, RAW).await;
    assert!(request.send(Ok(ready)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(cached).await.unwrap());
    peer.await.unwrap();

    let blocked = fetch(&fixture, 1);
    let request = connection(&mut fixture).await;
    assert!(request.send(Err(ImapError::ProviderPolicy)).is_ok());
    let failed = finished(blocked).await.unwrap();
    assert_eq!(failed.summary.body_state, BodyState::Failed);
    assert_eq!(failed.body_failure, Some(BodyFailureCode::ProviderPolicy));
    assert!(
        !serde_json::to_string(&failed)
            .unwrap()
            .contains("Unsafe Login")
    );
    tokio::task::yield_now().await;
    assert!(fixture.connections.try_recv().is_err());
    assert_ready(
        &fixture
            .manager
            .fetch(fixture.messages[0].clone())
            .await
            .unwrap(),
    );
    assert!(fixture.connections.try_recv().is_err());

    let retry = fetch(&fixture, 1);
    let request = connection(&mut fixture).await;
    let (ready, release, peer) = session(2, 7, RAW).await;
    assert!(request.send(Ok(ready)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(retry).await.unwrap());
    peer.await.unwrap();
}

#[tokio::test]
async fn body_fetch_emits_typed_diagnostics_for_download_cache_hit_rebuild_and_failure() {
    let mut fixture = fixture(&[None, None]);

    // 1) Failed download emits Failed with controlled error code and no private text.
    let failed_job = fetch(&fixture, 0);
    for attempt in 0..3 {
        assert!(
            connection(&mut fixture)
                .await
                .send(Err(ImapError::Net(crate::net::NetError::Connect(
                    "private.example.invalid".into(),
                ))))
                .is_ok()
        );
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }
    assert_eq!(
        finished(failed_job).await.unwrap().body_failure,
        Some(BodyFailureCode::Network)
    );

    // 2) Subsequent download succeeds and emits Downloaded with bytes_received.
    let ok_job = fetch(&fixture, 0);
    let req = connection(&mut fixture).await;
    let (ready, release, peer) = session(1, 7, RAW).await;
    assert!(req.send(Ok(ready)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(ok_job).await.unwrap());
    peer.await.unwrap();

    // 3) Re-fetching cached message emits CacheHit without opening connection.
    assert_ready(
        &fixture
            .manager
            .fetch(fixture.messages[0].clone())
            .await
            .unwrap(),
    );

    // 4) Outdated sanitizer version triggers local rebuild and emits Rebuilt.
    {
        let db =
            rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
        db.execute("UPDATE message_bodies SET sanitizer_version = 0", [])
            .unwrap();
    }
    fixture
        .manager
        .refresh(fixture.messages[0].clone())
        .await
        .unwrap();

    // 5) UIDVALIDITY mismatch emits Stale.
    let stale_job = fetch(&fixture, 1);
    let req = connection(&mut fixture).await;
    let (stale_session, release, peer) = session(2, 999, RAW).await;
    assert!(req.send(Ok(stale_session)).is_ok());
    drop(release);
    assert_eq!(
        finished(stale_job).await.unwrap().body_failure,
        Some(BodyFailureCode::Stale)
    );
    peer.await.unwrap();

    let events = fixture.diagnostics.lock().unwrap().clone();
    let json = serde_json::to_string(&events).unwrap();
    assert!(!json.contains("private.example.invalid"));
    assert!(!json.contains("synthetic body"));

    assert!(events.iter().any(|e| matches!(
        e,
        DiagnosticEvent::BodyFetch {
            mode: BodyFetchMode::Foreground,
            outcome: BodyFetchOutcome::Failed,
            attempts: 3,
            failure: Some(BodyFailureCode::Network),
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        DiagnosticEvent::BodyFetch {
            mode: BodyFetchMode::Foreground,
            outcome: BodyFetchOutcome::Downloaded,
            bytes_received,
            attempts: 1,
            failure: None,
            ..
        } if *bytes_received == RAW.len() as u64
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        DiagnosticEvent::BodyFetch {
            mode: BodyFetchMode::Foreground,
            outcome: BodyFetchOutcome::CacheHit,
            bytes_received: 0,
            attempts: 0,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        DiagnosticEvent::BodyFetch {
            mode: BodyFetchMode::Refresh,
            outcome: BodyFetchOutcome::Rebuilt,
            failure: None,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        DiagnosticEvent::BodyFetch {
            mode: BodyFetchMode::Foreground,
            outcome: BodyFetchOutcome::Stale,
            failure: Some(BodyFailureCode::Stale),
            ..
        }
    )));
}

#[tokio::test]
async fn transient_failure_retries_and_downloads_on_second_attempt() {
    let mut fixture = fixture(&[None]);
    let job = fetch(&fixture, 0);
    assert!(
        connection(&mut fixture)
            .await
            .send(Err(ImapError::Protocol("EOF".into())))
            .is_ok()
    );
    let request = connection(&mut fixture).await;
    let (session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(job).await.unwrap());
    server.await.unwrap();
    assert!(
        fixture
            .diagnostics
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(
                event,
                crate::diagnostics::DiagnosticEvent::BodyFetch {
                    outcome: BodyFetchOutcome::Downloaded,
                    attempts: 2,
                    ..
                }
            ))
    );
}

#[tokio::test]
async fn retiring_account_during_backoff_prevents_another_connection() {
    let mut fixture = fixture(&[None]);
    let job = fetch(&fixture, 0);
    assert!(
        connection(&mut fixture)
            .await
            .send(Err(ImapError::Timeout))
            .is_ok()
    );
    tokio::time::sleep(Duration::from_millis(1)).await;
    fixture.manager.retire(&fixture.account.id);
    assert!(finished(job).await.is_err());
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(fixture.connections.try_recv().is_err());
}

#[tokio::test]
async fn refetch_replaces_cached_ready_body_and_retires_superseded_blob() {
    let mut fixture = fixture(&[None]);
    let initial = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (ready, release, peer) = session(1, 7, RAW).await;
    assert!(request.send(Ok(ready)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(initial).await.unwrap());
    peer.await.unwrap();

    let updated_raw: &[u8] = b"From: Alice <alice@example.com>\r\n\
Subject: Hello\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Refetched complete content";
    let manager = fixture.manager.clone();
    let id = fixture.messages[0].clone();
    let reload = tokio::spawn(async move { manager.refetch(id).await });
    let request = connection(&mut fixture).await;
    let (ready, release, peer) = session(1, 7, updated_raw).await;
    assert!(request.send(Ok(ready)).is_ok());
    release.send(()).unwrap();
    let detail = finished(reload).await.unwrap();
    peer.await.unwrap();

    assert_eq!(detail.summary.body_state, BodyState::Ready);
    assert_eq!(detail.body_failure, None);
    assert_eq!(
        detail.body.as_ref().and_then(|body| body.text.as_deref()),
        Some("Refetched complete content")
    );
    assert_eq!(detail.summary.preview, "Refetched complete content");

    let db = rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
    let retired_count: i64 = db
        .query_row("SELECT COUNT(*) FROM blob_retirements", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(retired_count, 1);
}

#[tokio::test]
async fn failed_refetch_preserves_existing_ready_body_in_storage_and_reports_transient_failure() {
    let mut fixture = fixture(&[None]);
    let initial = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (ready, release, peer) = session(1, 7, RAW).await;
    assert!(request.send(Ok(ready)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(initial).await.unwrap());
    peer.await.unwrap();

    let manager = fixture.manager.clone();
    let id = fixture.messages[0].clone();
    let reload = tokio::spawn(async move { manager.refetch(id).await });
    for attempt in 0..3 {
        assert!(
            connection(&mut fixture)
                .await
                .send(Err(ImapError::Net(crate::net::NetError::Connect(
                    "vpn.example.invalid".into(),
                ))))
                .is_ok()
        );
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }
    let detail = finished(reload).await.unwrap();
    assert_eq!(detail.summary.body_state, BodyState::Ready);
    assert_eq!(detail.body_failure, Some(BodyFailureCode::Network));
    assert_eq!(
        detail.body.as_ref().and_then(|body| body.text.as_deref()),
        Some("synthetic body")
    );

    // Persisted storage remains cleanly ready with no stored failure.
    let stored = fixture
        .service
        .lock()
        .unwrap()
        .get_email(&fixture.messages[0])
        .unwrap();
    assert_eq!(stored.summary.body_state, BodyState::Ready);
    assert_eq!(stored.body_failure, None);
    assert_eq!(
        stored.body.as_ref().and_then(|body| body.text.as_deref()),
        Some("synthetic body")
    );
}

#[tokio::test]
async fn refetch_can_recover_linked_message_previously_marked_stale() {
    let mut fixture = fixture(&[None]);
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    // Simulate a transient UIDVALIDITY mismatch / missing-body reply that marked it stale.
    let (mismatch, release, peer) = session(1, 99, RAW).await;
    assert!(request.send(Ok(mismatch)).is_ok());
    release.send(()).unwrap();
    let failed = finished(first).await.unwrap();
    peer.await.unwrap();
    assert_eq!(failed.summary.body_state, BodyState::Failed);
    assert_eq!(failed.body_failure, Some(BodyFailureCode::Stale));

    // Normal fetch skips stale messages without reconnecting.
    let skipped = fixture
        .manager
        .fetch(fixture.messages[0].clone())
        .await
        .unwrap();
    assert_eq!(skipped.summary.body_state, BodyState::Failed);
    assert!(fixture.connections.try_recv().is_err());

    // Explicit refetch retries the remote download and recovers to ready.
    let manager = fixture.manager.clone();
    let id = fixture.messages[0].clone();
    let reload = tokio::spawn(async move { manager.refetch(id).await });
    let request = connection(&mut fixture).await;
    let (ready, release, peer) = session(1, 7, RAW).await;
    assert!(request.send(Ok(ready)).is_ok());
    release.send(()).unwrap();
    let recovered = finished(reload).await.unwrap();
    peer.await.unwrap();
    assert_ready(&recovered);
}

async fn reusable_session(
    events: mpsc::UnboundedSender<String>,
) -> (imap::Session, JoinHandle<()>) {
    reusable_session_with_raw(events, RAW).await
}

async fn reusable_session_with_raw(
    events: mpsc::UnboundedSender<String>,
    raw: &'static [u8],
) -> (imap::Session, JoinHandle<()>) {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server
            .get_mut()
            .write_all(b"* OK synthetic\r\n")
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "LOGIN \"fixture\" \"synthetic-password\"").await;
        server
            .get_mut()
            .write_all(format!("{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "CAPABILITY").await;
        server
            .get_mut()
            .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        while let Ok(command) = read_command(&mut server).await {
            let Some((tag, value)) = command.trim_end().split_once(' ') else {
                break;
            };
            if value == "NOOP" {
                events.send("NOOP".into()).unwrap();
                server
                    .get_mut()
                    .write_all(format!("{tag} OK\r\n").as_bytes())
                    .await
                    .unwrap();
            } else if value == "EXAMINE \"INBOX\"" {
                events.send("EXAMINE".into()).unwrap();
                server
                    .get_mut()
                    .write_all(
                        format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes(),
                    )
                    .await
                    .unwrap();
            } else if let Some(rest) = value.strip_prefix("UID FETCH ") {
                let uid: u32 = rest
                    .split_ascii_whitespace()
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                events.send(format!("FETCH {uid}")).unwrap();
                let mut reply =
                    format!("* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n", raw.len()).into_bytes();
                reply.extend_from_slice(raw);
                reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
                server.get_mut().write_all(&reply).await.unwrap();
            } else {
                break;
            }
        }
    });
    let login = ImapLogin {
        host: "imap.example.test".into(),
        port: 993,
        tls: crate::accounts::types::TlsMode::Implicit,
        username: "fixture".into(),
        credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    };
    let session = imap::test_body_session(Box::new(client), &login)
        .await
        .unwrap();
    (session, server)
}

async fn read_command(server: &mut BufReader<DuplexStream>) -> Result<String, std::io::Error> {
    let mut command = String::new();
    server.read_line(&mut command).await?;
    Ok(command)
}

#[tokio::test]
async fn consecutive_same_folder_bodies_reuse_one_session_and_skip_examine() {
    let mut fixture = fixture(&[None, None]);
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (events, mut observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_session(events).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_ready(&finished(first).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 1"));

    let second = fetch(&fixture, 1);
    assert_ready(&finished(second).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 2"));
    assert!(
        timeout(Duration::from_millis(25), observed.recv())
            .await
            .is_err()
    );
    assert!(fixture.connections.try_recv().is_err());
    let reused = fixture.diagnostics.lock().unwrap().iter().any(|event| {
        matches!(event, crate::diagnostics::DiagnosticEvent::BodyFetch {
            session_reused: true, attempts, ..
        } if *attempts >= 1)
    });
    assert!(reused);
    server.abort();

    {
        let mut service = fixture.service.lock().unwrap();
        fixture
            .manager
            .restart(&fixture.account.id, &mut service)
            .unwrap();
    }
    assert!(
        fixture
            .manager
            .shared
            .flights
            .lock()
            .unwrap()
            .idle_sessions
            .is_empty()
    );
}

#[tokio::test]
async fn a_closed_idle_session_reconnects_without_spending_fresh_retries() {
    let mut fixture = fixture(&[None, None]);
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (first_session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(first_session)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(first).await.unwrap());
    server.await.unwrap();

    let second = fetch(&fixture, 1);
    let request = connection(&mut fixture).await;
    let (second_session, release, server) = session(2, 7, RAW).await;
    assert!(request.send(Ok(second_session)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(second).await.unwrap());
    server.await.unwrap();
    let body_events: Vec<_> = fixture
        .diagnostics
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            crate::diagnostics::DiagnosticEvent::BodyFetch {
                attempts,
                session_reused,
                ..
            } => Some((*attempts, *session_reused)),
            _ => None,
        })
        .collect();
    assert_eq!(body_events, [(1, false), (2, false)]);
}

#[tokio::test]
async fn failed_full_upgrade_keeps_the_ready_partial_body_available() {
    let mut fixture = fixture(&[None]);
    {
        let mut service = fixture.service.lock().unwrap();
        let identity = service.body_identity(&fixture.messages[0]).unwrap();
        let blob = service.body_blobs().put(RAW).unwrap();
        let rendered = crate::mail::render::render(RAW, &identity.message_id).unwrap();
        assert!(service.body_begin(&identity).unwrap());
        assert!(
            service
                .body_commit_download(&identity, &blob, &rendered, true, false)
                .unwrap()
        );
    }

    let manager = fixture.manager.clone();
    let id = fixture.messages[0].clone();
    let upgrade = tokio::spawn(async move { manager.fetch_full(id).await });
    for _ in 0..MAX_BODY_FETCH_ATTEMPTS {
        assert!(
            connection(&mut fixture)
                .await
                .send(Err(ImapError::Net(crate::net::NetError::Connect(
                    "synthetic offline".into(),
                ))))
                .is_ok()
        );
    }
    assert_eq!(
        finished(upgrade).await.unwrap_err().code,
        ErrorCode::BodyFetchFailed
    );
    assert_eq!(state(&fixture, 0), BodyState::Ready);
    let cached = {
        let service = fixture.service.lock().unwrap();
        let identity = service.body_identity(&fixture.messages[0]).unwrap();
        service.body_cache(&identity).unwrap().unwrap()
    };
    assert!(cached.is_partial);
}

#[tokio::test]
async fn successful_full_upgrade_replaces_the_stub_with_attachment_bytes() {
    const PARTIAL: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <body@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"upgrade\"\r\n\r\n--upgrade\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\nsynthetic body\r\n--upgrade\r\nContent-Type: application/octet-stream; name=\"note.bin\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"note.bin\"\r\nX-MailX-Deferred-Attachment: 4\r\n\r\n\r\n--upgrade--\r\n";
    const COMPLETE: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <body@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"upgrade\"\r\n\r\n--upgrade\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\nsynthetic body\r\n--upgrade\r\nContent-Type: application/octet-stream; name=\"note.bin\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"note.bin\"\r\n\r\nZGF0YQ==\r\n--upgrade--\r\n";

    let mut fixture = fixture(&[None]);
    {
        let mut service = fixture.service.lock().unwrap();
        let identity = service.body_identity(&fixture.messages[0]).unwrap();
        let blob = service.body_blobs().put(PARTIAL).unwrap();
        let rendered =
            crate::mail::render::render_stored(PARTIAL, &identity.message_id, true).unwrap();
        assert!(service.body_begin(&identity).unwrap());
        assert!(
            service
                .body_commit_download(&identity, &blob, &rendered, true, false)
                .unwrap()
        );
    }

    let manager = fixture.manager.clone();
    let id = fixture.messages[0].clone();
    let upgrade = tokio::spawn(async move { manager.fetch_full(id).await });
    let request = connection(&mut fixture).await;
    let (session, release, server) = session(1, 7, COMPLETE).await;
    assert!(request.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(upgrade).await.unwrap());
    server.await.unwrap();

    let (identity, cached, blobs) = {
        let service = fixture.service.lock().unwrap();
        let identity = service.body_identity(&fixture.messages[0]).unwrap();
        let cached = service.body_cache(&identity).unwrap().unwrap();
        (identity, cached, service.body_blobs())
    };
    assert!(!cached.is_partial);
    let raw = blobs.read(&cached.raw).unwrap();
    assert_eq!(raw, COMPLETE);
    let part = cached
        .rendered
        .parts
        .iter()
        .find(|part| part.filename.as_deref() == Some("note.bin"))
        .unwrap();
    let content = crate::mail::render::attachment_content(&raw, part.part_index).unwrap();
    assert_eq!(content.bytes, b"data");
    assert!(
        !fixture
            .service
            .lock()
            .unwrap()
            .body_is_partial(&identity)
            .unwrap()
    );
}

#[tokio::test]
async fn explicit_refetch_on_large_partial_message_fetches_full_mime_and_preserves_on_error() {
    const PARTIAL: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <body@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"upgrade\"\r\n\r\n--upgrade\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\nsynthetic body\r\n--upgrade\r\nContent-Type: application/octet-stream; name=\"note.bin\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"note.bin\"\r\nX-MailX-Deferred-Attachment: 4\r\n\r\n\r\n--upgrade--\r\n";
    const COMPLETE: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <body@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"upgrade\"\r\n\r\n--upgrade\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\nrefetched full body\r\n--upgrade\r\nContent-Type: application/octet-stream; name=\"note.bin\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"note.bin\"\r\n\r\nZGF0YQ==\r\n--upgrade--\r\n";

    // Size 300 KiB exceeds the 256 KiB BODYSTRUCTURE threshold, so any non-full
    // fetch would query BODYSTRUCTURE first and fail against `session(...)`.
    let mut fixture = fixture(&[Some(300 * 1024)]);
    {
        let mut service = fixture.service.lock().unwrap();
        let identity = service.body_identity(&fixture.messages[0]).unwrap();
        let blob = service.body_blobs().put(PARTIAL).unwrap();
        let rendered =
            crate::mail::render::render_stored(PARTIAL, &identity.message_id, true).unwrap();
        assert!(service.body_begin(&identity).unwrap());
        assert!(
            service
                .body_commit_download(&identity, &blob, &rendered, true, false)
                .unwrap()
        );
    }

    // 1. Offline explicit refetch preserves the readable partial cache in SQLite
    //    while returning the transient failure code on the DTO (#546 contract).
    let manager = fixture.manager.clone();
    let id = fixture.messages[0].clone();
    let failed_reload = tokio::spawn(async move { manager.refetch(id).await });
    for _ in 0..MAX_BODY_FETCH_ATTEMPTS {
        assert!(
            connection(&mut fixture)
                .await
                .send(Err(ImapError::Net(crate::net::NetError::Connect(
                    "synthetic offline".into(),
                ))))
                .is_ok()
        );
    }
    let preserved_dto = finished(failed_reload).await.unwrap();
    assert_eq!(preserved_dto.summary.body_state, BodyState::Ready);
    assert_eq!(preserved_dto.body_failure, Some(BodyFailureCode::Network));
    {
        let service = fixture.service.lock().unwrap();
        let identity = service.body_identity(&fixture.messages[0]).unwrap();
        assert!(service.body_is_partial(&identity).unwrap());
    }

    // 2. Online explicit refetch forces a full `BODY.PEEK[]` download without
    //    `BODYSTRUCTURE` and clears `is_partial`.
    let manager = fixture.manager.clone();
    let id = fixture.messages[0].clone();
    let reload = tokio::spawn(async move { manager.refetch(id).await });
    let request = connection(&mut fixture).await;
    let (ready, release, server) = session(1, 7, COMPLETE).await;
    assert!(request.send(Ok(ready)).is_ok());
    release.send(()).unwrap();
    let detail = finished(reload).await.unwrap();
    server.await.unwrap();

    assert_eq!(detail.summary.body_state, BodyState::Ready);
    assert_eq!(detail.body_failure, None);
    assert_eq!(
        detail.body.as_ref().and_then(|body| body.text.as_deref()),
        Some("refetched full body")
    );
    let service = fixture.service.lock().unwrap();
    let identity = service.body_identity(&fixture.messages[0]).unwrap();
    assert!(!service.body_is_partial(&identity).unwrap());
}

#[tokio::test]
async fn poisoned_partial_fetch_discards_session_and_falls_back_on_a_fresh_connection() {
    const COMPLETE: &[u8] = b"From: sender@example.test\r\nSubject: fallback\r\nMessage-ID: <fresh@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nfresh full fallback body\r\n";

    let mut fixture = fixture(&[Some(300 * 1024)]);
    let read_task = fetch(&fixture, 0);

    // First connection fails mid-stream during section fetch (leaving unread bytes on socket).
    let first_request = connection(&mut fixture).await;
    let (client, server) = tokio::io::duplex(32 * 1024);
    let poisoned_peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        for (verb, reply) in [
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "EXAMINE",
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
            ),
        ] {
            let line = read_command(&mut server).await.unwrap();
            assert!(line.contains(verb), "expected {verb}, got {line}");
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
        let line = read_command(&mut server).await.unwrap();
        assert!(
            line.contains("BODYSTRUCTURE"),
            "expected BODYSTRUCTURE, got {line}"
        );
        let tag = line.split_ascii_whitespace().next().unwrap();
        // Malformed literal declaration `{abc}\r\n` trips ReceiveGuard mid-response before tagged OK!
        server
            .get_mut()
            .write_all(
                format!("* 1 FETCH (UID 1 BODYSTRUCTURE {{abc}}\r\njunk\r\n{tag} OK\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
    });
    let first_session = imap::test_body_session(
        Box::new(client),
        &ImapLogin {
            host: "imap.example.test".into(),
            port: 993,
            tls: crate::accounts::types::TlsMode::Implicit,
            username: "fixture".into(),
            credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
                "synthetic-password".into(),
            )),
            trusted_certificate: None,
        },
    )
    .await
    .unwrap();
    assert!(first_request.send(Ok(first_session)).is_ok());

    // BodyManager immediately discards the poisoned session and requests a fresh connection
    // with `force_full = true` (`UID FETCH 1 (UID BODY.PEEK[])`, no second BODYSTRUCTURE).
    let second_request = connection(&mut fixture).await;
    let (second_session, release, second_peer) = session(1, 7, COMPLETE).await;
    assert!(second_request.send(Ok(second_session)).is_ok());
    release.send(()).unwrap();

    let detail = finished(read_task).await.unwrap();
    poisoned_peer.await.unwrap();
    second_peer.await.unwrap();

    assert_eq!(detail.summary.body_state, BodyState::Ready);
    assert_eq!(
        detail.body.as_ref().and_then(|body| body.text.as_deref()),
        Some("fresh full fallback body\r\n")
    );
    // Only the clean second session may reside in `idle_sessions`.
    let idle_is_clean = fixture
        .manager
        .shared
        .flights
        .lock()
        .unwrap()
        .idle_sessions
        .get(&fixture.account.id)
        .is_some_and(|idle| idle.session.is_body_reusable());
    assert!(idle_is_clean);
}

#[tokio::test]
async fn failed_uncached_full_fetch_returns_body_fetch_failed() {
    let mut fixture = fixture(&[None]);
    let manager = fixture.manager.clone();
    let id = fixture.messages[0].clone();
    let full = tokio::spawn(async move { manager.fetch_full(id).await });
    for _ in 0..MAX_BODY_FETCH_ATTEMPTS {
        assert!(
            connection(&mut fixture)
                .await
                .send(Err(ImapError::Net(crate::net::NetError::Connect(
                    "synthetic offline".into(),
                ))))
                .is_ok()
        );
    }
    assert_eq!(
        finished(full).await.unwrap_err().code,
        ErrorCode::BodyFetchFailed
    );
    assert_eq!(state(&fixture, 0), BodyState::Failed);
}

#[tokio::test]
async fn fetch_full_joining_failing_foreground_flight_fails_immediately_without_second_retry_storm()
{
    let mut fixture = fixture(&[None]);
    let foreground_manager = fixture.manager.clone();
    let full_manager = fixture.manager.clone();
    let id_fg = fixture.messages[0].clone();
    let id_full = fixture.messages[0].clone();

    let foreground = tokio::spawn(async move { foreground_manager.fetch(id_fg).await });
    // Wait until the foreground flight is actually in flight and requests its first connection.
    let first_attempt = connection(&mut fixture).await;

    // Now join the same in-flight message with ReadMode::Full (`fetch_full`).
    let full = tokio::spawn(async move { full_manager.fetch_full(id_full).await });
    tokio::task::yield_now().await;

    assert!(
        first_attempt
            .send(Err(ImapError::Net(crate::net::NetError::Connect(
                "synthetic offline".into(),
            ))))
            .is_ok()
    );
    for _ in 1..MAX_BODY_FETCH_ATTEMPTS {
        assert!(
            connection(&mut fixture)
                .await
                .send(Err(ImapError::Net(crate::net::NetError::Connect(
                    "synthetic offline".into(),
                ))))
                .is_ok()
        );
    }

    let detail = finished(foreground).await.unwrap();
    assert_eq!(detail.summary.body_state, BodyState::Failed);
    assert_eq!(
        finished(full).await.unwrap_err().code,
        ErrorCode::BodyFetchFailed
    );
    // Crucially, `fetch_full` must NOT have triggered a second retry storm.
    assert!(
        timeout(Duration::from_millis(80), fixture.connections.recv())
            .await
            .is_err(),
        "fetch_full must not start a second connection attempt after joining a failed foreground flight"
    );
}

#[tokio::test]
async fn body_download_progress_emits_for_large_foreground_and_is_silent_for_prefetch() {
    let directory = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(directory.path(), secrets).unwrap();
    let account = create_account(&mut service, "progress");
    let (_target, messages) = seed(
        &mut service,
        &account,
        &[Some(64 * 1024), Some(2 * 1024 * 1024)],
    );
    service
        .storage()
        .db
        .execute(
            "UPDATE messages SET received_at = CASE WHEN id = ?1 THEN '2026-10-20T00:00:00.000Z' ELSE '2026-10-19T00:00:00.000Z' END WHERE id IN (?1, ?2)",
            [&messages[0], &messages[1]],
        )
        .unwrap();
    let service = Arc::new(Mutex::new(service));
    let recorded = Arc::new(Mutex::new(Vec::<crate::events::BodyDownloadProgress>::new()));
    let sink_events = recorded.clone();
    let events: crate::events::Events = Arc::new(move |event: &crate::events::CoreEvent| {
        if let crate::events::CoreEvent::BodyDownloadProgress(progress) = event {
            sink_events.lock().unwrap().push(progress.clone());
        }
    });
    let manager = BodyManager::new(&service, Handle::current(), None).with_events(events);
    let (connector, mut connections) = mpsc::unbounded_channel();
    manager.set_test_connector(connector);
    let manager = Arc::new(manager);

    let payload = format!(
        "From: sender@example.test\r\nSubject: Large\r\n\r\n{}\r\n",
        "A".repeat(64 * 1024)
    )
    .into_bytes();
    let payload_static: &'static [u8] = Box::leak(payload.into_boxed_slice());

    // 1. Background offline window download must NOT emit any BodyDownloadProgress events.
    manager.set_offline_window(OfflineWindow::All, 1).unwrap();
    let req = timeout(Duration::from_secs(5), connections.recv())
        .await
        .unwrap()
        .unwrap();
    let (client, server) = tokio::io::duplex(8 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server
            .get_mut()
            .write_all(b"* OK synthetic\r\n")
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "LOGIN \"fixture\" \"synthetic-password\"").await;
        server
            .get_mut()
            .write_all(format!("{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "CAPABILITY").await;
        server
            .get_mut()
            .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "EXAMINE \"INBOX\"").await;
        server
            .get_mut()
            .write_all(format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "UID FETCH 1 (UID BODY.PEEK[])").await;
        let mut reply =
            format!("* 1 FETCH (UID 1 BODY[] {{{}}}\r\n", payload_static.len()).into_bytes();
        reply.extend_from_slice(payload_static);
        reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let sess = imap::test_body_session(
        Box::new(client),
        &ImapLogin {
            host: "imap.example.test".into(),
            port: 993,
            tls: crate::accounts::types::TlsMode::Implicit,
            username: "fixture".into(),
            credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
                "synthetic-password".into(),
            )),
            trusted_certificate: None,
        },
    )
    .await
    .unwrap();
    assert!(req.send(Ok(sess)).is_ok());
    peer.await.unwrap();
    // Wait for message 0 to commit, then stop offline window downloads so message 1 stays uncached.
    timeout(Duration::from_secs(5), async {
        while service
            .lock()
            .unwrap()
            .get_email(&messages[0])
            .unwrap()
            .summary
            .body_state
            != BodyState::Ready
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("offline window download of message 0 must commit");
    manager.set_offline_window(OfflineWindow::Off, 2).unwrap();
    // Wait for any aborted offline flight and the account's offline worker to finish
    // tearing down (releasing the per-account semaphore permit and dropping any stale
    // connection receiver) before starting the foreground fetch.
    timeout(Duration::from_secs(5), async {
        loop {
            let settled = {
                let flights = manager.shared.flights.lock().unwrap();
                flights.offline_workers.is_empty()
                    && flights.messages.is_empty()
                    && flights
                        .accounts
                        .get(&account.id)
                        .is_none_or(|sem| sem.available_permits() == 1)
            };
            if settled {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("aborted offline work must settle after disabling offline window");
    while connections.try_recv().is_ok() {}
    manager.shared.flights.lock().unwrap().idle_sessions.clear();
    assert!(
        recorded.lock().unwrap().is_empty(),
        "background prefetch must never emit BodyDownloadProgress events"
    );

    // 2. Foreground full fetch of message 1 MUST emit intermediate (`done: false`) + terminal (`done: true`).
    let fg_manager = manager.clone();
    let msg1 = messages[1].clone();
    let full = tokio::spawn(async move { fg_manager.fetch_full(msg1).await });
    let (client2, server2) = tokio::io::duplex(8 * 1024);
    let peer2 = tokio::spawn(async move {
        let mut server = BufReader::new(server2);
        server
            .get_mut()
            .write_all(b"* OK synthetic\r\n")
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "LOGIN \"fixture\" \"synthetic-password\"").await;
        server
            .get_mut()
            .write_all(format!("{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "CAPABILITY").await;
        server
            .get_mut()
            .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "EXAMINE \"INBOX\"").await;
        server
            .get_mut()
            .write_all(format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "UID FETCH 2 (UID BODY.PEEK[])").await;
        let header =
            format!("* 2 FETCH (UID 2 BODY[] {{{}}}\r\n", payload_static.len()).into_bytes();
        server.get_mut().write_all(&header).await.unwrap();
        for chunk in payload_static.chunks(8 * 1024) {
            server.get_mut().write_all(chunk).await.unwrap();
            server.get_mut().flush().await.unwrap();
        }
        server
            .get_mut()
            .write_all(format!(")\r\n{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
    });
    let sess2 = imap::test_body_session(
        Box::new(client2),
        &ImapLogin {
            host: "imap.example.test".into(),
            port: 993,
            tls: crate::accounts::types::TlsMode::Implicit,
            username: "fixture".into(),
            credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
                "synthetic-password".into(),
            )),
            trusted_certificate: None,
        },
    )
    .await
    .unwrap();
    // Deliver the session atomically so any stale closed sender is skipped without losing `sess2`.
    let mut pending = Ok(sess2);
    loop {
        let req = timeout(Duration::from_secs(5), connections.recv())
            .await
            .unwrap()
            .unwrap();
        match req.send(pending) {
            Ok(()) => break,
            Err(returned) => pending = returned,
        }
    }
    finished(full).await.unwrap();
    peer2.await.unwrap();

    let events_seen = recorded.lock().unwrap().clone();
    assert!(
        events_seen
            .iter()
            .any(|e| e.email_id == messages[1] && !e.done && e.downloaded_bytes > 0),
        "expected at least one intermediate BodyDownloadProgress event, got {events_seen:?}"
    );
    let last = events_seen.last().expect("expected terminal event");
    assert_eq!(last.email_id, messages[1]);
    assert!(last.done);
    assert_eq!(last.downloaded_bytes, payload_static.len() as u64);
    assert_eq!(last.total_bytes, Some(payload_static.len() as u64));
}

#[tokio::test]
async fn neighbor_prefetch_reuses_warm_same_folder_session_without_new_connections_or_examine() {
    let mut fixture = fixture(&[Some(RAW.len() as u32); 6]);
    {
        let db =
            rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
        for (idx, id) in fixture.messages.iter().enumerate() {
            db.execute(
                "UPDATE messages SET received_at = ?1 WHERE id = ?2",
                rusqlite::params![format!("2026-10-19T00:0{idx}:00.000Z"), id],
            )
            .unwrap();
        }
    }
    fixture
        .manager
        .set_offline_window(OfflineWindow::Days30, 1)
        .unwrap();

    // Opening message 2 (UID 3) establishes and caches a warm selected INBOX session.
    let open_middle = fetch(&fixture, 2);
    let request = connection(&mut fixture).await;
    let (events, mut observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_session(events).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_ready(&finished(open_middle).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 3"));

    // Neighbor prefetch warms up to 2 older (messages 1, 0 -> UIDs 2, 1) and
    // 2 newer (messages 3, 4 -> UIDs 4, 5) while leaving distance-3 message 5 untouched.
    let (cached_tx, mut cached_rx) = mpsc::unbounded_channel();
    fixture
        .manager
        .prefetch_neighbors(fixture.messages[2].clone(), move |ids| {
            cached_tx.send(ids).unwrap();
        });

    let mut notified = Vec::new();
    while notified.len() < 4 {
        let batch = timeout(Duration::from_secs(3), cached_rx.recv())
            .await
            .unwrap()
            .unwrap();
        notified.extend(batch);
    }
    assert_eq!(
        notified,
        vec![
            fixture.messages[1].clone(),
            fixture.messages[0].clone(),
            fixture.messages[3].clone(),
            fixture.messages[4].clone(),
        ]
    );
    for expected_fetch in ["FETCH 2", "FETCH 1", "FETCH 4", "FETCH 5"] {
        assert_eq!(observed.recv().await.as_deref(), Some(expected_fetch));
    }
    assert!(
        timeout(Duration::from_millis(30), observed.recv())
            .await
            .is_err()
    );
    assert!(fixture.connections.try_recv().is_err());
    for idx in [0, 1, 2, 3, 4] {
        assert_eq!(state(&fixture, idx), BodyState::Ready);
    }
    assert_eq!(state(&fixture, 5), BodyState::Missing);
    server.abort();
}

#[tokio::test]
async fn neighbor_prefetch_does_not_connect_when_no_matching_warm_session_is_open() {
    let mut fixture = fixture(&[Some(RAW.len() as u32); 3]);
    {
        let db =
            rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
        for (idx, id) in fixture.messages.iter().enumerate() {
            db.execute(
                "UPDATE messages SET received_at = ?1 WHERE id = ?2",
                rusqlite::params![format!("2026-10-19T00:0{idx}:00.000Z"), id],
            )
            .unwrap();
        }
    }
    fixture
        .manager
        .set_offline_window(OfflineWindow::Days30, 1)
        .unwrap();

    // 1. No idle session open: neighbor prefetch must be a complete no-op.
    fixture
        .manager
        .prefetch_neighbors(fixture.messages[1].clone(), |_| {
            panic!("cold neighbor prefetch must not download anything");
        });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(fixture.connections.try_recv().is_err());
    assert_eq!(state(&fixture, 0), BodyState::Missing);
    assert_eq!(state(&fixture, 2), BodyState::Missing);

    // 2. Warm idle session open on a different folder ("Archive"): must not
    //    connect, examine INBOX, or evict the other folder's warm session.
    let (events, mut observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_session(events).await;
    fixture
        .manager
        .shared
        .flights
        .lock()
        .unwrap()
        .idle_sessions
        .insert(
            fixture.account.id.clone(),
            IdleBodySession {
                mailbox_source_id: fixture.account.mailbox_source_id.clone(),
                account_revision: fixture.account.revision,
                selected: Some(("Archive".into(), 7)),
                last_used: Instant::now(),
                last_alive: Instant::now(),
                session,
            },
        );

    fixture
        .manager
        .prefetch_neighbors(fixture.messages[1].clone(), |_| {
            panic!("mismatched folder session must not prefetch neighbors");
        });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(fixture.connections.try_recv().is_err());
    assert!(observed.try_recv().is_err());
    assert!(
        fixture
            .manager
            .shared
            .flights
            .lock()
            .unwrap()
            .idle_sessions
            .get(&fixture.account.id)
            .is_some_and(|idle| idle.selected.as_ref() == Some(&("Archive".to_string(), 7)))
    );
    server.abort();
}

#[tokio::test]
async fn neighbor_prefetch_warm_session_loss_resets_without_failure_diagnostic() {
    let mut fixture = fixture(&[Some(RAW.len() as u32); 3]);
    fixture
        .manager
        .set_offline_window(OfflineWindow::Days30, 1)
        .unwrap();

    let (events, _observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_session(events).await;
    let gate = Arc::new(tokio::sync::Semaphore::new(1));
    let permit = gate.clone().acquire_owned().await.unwrap();
    {
        let mut flights = fixture.manager.shared.flights.lock().unwrap();
        flights.accounts.insert(fixture.account.id.clone(), gate);
        flights.idle_sessions.insert(
            fixture.account.id.clone(),
            IdleBodySession {
                mailbox_source_id: fixture.account.mailbox_source_id.clone(),
                account_revision: fixture.account.revision,
                selected: Some(("INBOX".into(), 7)),
                last_used: Instant::now(),
                last_alive: Instant::now(),
                session,
            },
        );
    }

    let (waiter, _) = fixture
        .manager
        .register(
            fixture.messages[0].clone(),
            ReadMode::Neighbor,
            Instant::now(),
        )
        .await
        .unwrap()
        .expect("warm neighbor flight should register while warm session is present");

    // Simulate another operation consuming/dropping the warm session before the
    // queued warm-only neighbor job acquires the account gate.
    fixture
        .manager
        .shared
        .flights
        .lock()
        .unwrap()
        .idle_sessions
        .remove(&fixture.account.id);
    drop(permit);

    assert!(matches!(
        wait_for_body(waiter).await,
        FlightOutcome::PrefetchAborted
    ));
    assert_eq!(state(&fixture, 0), BodyState::Missing);
    assert!(fixture.connections.try_recv().is_err());

    let diagnostics = fixture.diagnostics.lock().unwrap().clone();
    assert!(
        !diagnostics
            .iter()
            .any(|event| matches!(event, DiagnosticEvent::InboxPrefetchFailure { .. })),
        "warm-only skip must not emit InboxPrefetchFailure diagnostic: {diagnostics:?}"
    );
    assert!(
        !diagnostics.iter().any(|event| matches!(
            event,
            DiagnosticEvent::BodyFetch {
                outcome: BodyFetchOutcome::Failed,
                ..
            }
        )),
        "warm-only skip must not emit BodyFetch::Failed metric: {diagnostics:?}"
    );

    // Must remain eligible for subsequent prefetch once a warm session returns.
    let (events2, mut observed2) = mpsc::unbounded_channel();
    let (session2, server2) = reusable_session(events2).await;
    fixture
        .manager
        .shared
        .flights
        .lock()
        .unwrap()
        .idle_sessions
        .insert(
            fixture.account.id.clone(),
            IdleBodySession {
                mailbox_source_id: fixture.account.mailbox_source_id.clone(),
                account_revision: fixture.account.revision,
                selected: Some(("INBOX".into(), 7)),
                last_used: Instant::now(),
                last_alive: Instant::now(),
                session: session2,
            },
        );
    let (waiter2, _) = fixture
        .manager
        .register(
            fixture.messages[0].clone(),
            ReadMode::Neighbor,
            Instant::now(),
        )
        .await
        .unwrap()
        .expect("skipped warm-only message must not be recorded in prefetch_skipped");
    assert!(matches!(wait_for_body(waiter2).await, FlightOutcome::Ready));
    assert_eq!(observed2.recv().await.as_deref(), Some("FETCH 1"));
    assert_eq!(state(&fixture, 0), BodyState::Ready);

    server.abort();
    server2.abort();
}

fn set_timing(fixture: &Fixture, timing: SessionTiming) {
    fixture.manager.shared.flights.lock().unwrap().timing = timing;
}

fn parked(fixture: &Fixture) -> (bool, bool) {
    let flights = fixture.manager.shared.flights.lock().unwrap();
    (
        flights.idle_sessions.contains_key(&fixture.account.id),
        flights.session_tasks.contains_key(&fixture.account.id),
    )
}

fn reused_downloads(fixture: &Fixture) -> Vec<(u32, bool)> {
    fixture
        .diagnostics
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            crate::diagnostics::DiagnosticEvent::BodyFetch {
                attempts,
                session_reused,
                ..
            } => Some((*attempts, *session_reused)),
            _ => None,
        })
        .collect()
}

async fn next_besides_noop(observed: &mut mpsc::UnboundedReceiver<String>) -> String {
    loop {
        let event = timeout(Duration::from_secs(3), observed.recv())
            .await
            .unwrap()
            .unwrap();
        if event != "NOOP" {
            return event;
        }
    }
}

async fn begin_warm_for(fixture: &Fixture, index: usize) {
    let shared = fixture.manager.shared.clone();
    let runtime = fixture.manager.runtime.clone();
    let id = fixture.messages[index].clone();
    tokio::task::spawn_blocking(move || begin_warm(&shared, &runtime, &id))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn a_parked_session_answers_keepalive_noop_and_stays_reusable() {
    let mut fixture = fixture(&[None, None]);
    set_timing(
        &fixture,
        SessionTiming {
            keepalive: Duration::from_millis(20),
            ..SessionTiming::default()
        },
    );
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (events, mut observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_session(events).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_ready(&finished(first).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 1"));
    // Several keep-alive rounds pass while the connection is parked.
    for _ in 0..2 {
        let noop = timeout(Duration::from_secs(3), observed.recv()).await;
        assert_eq!(noop.unwrap().as_deref(), Some("NOOP"));
    }
    assert_eq!(parked(&fixture), (true, true));

    let second = fetch(&fixture, 1);
    assert_ready(&finished(second).await.unwrap());
    assert_eq!(next_besides_noop(&mut observed).await, "FETCH 2");
    assert!(fixture.connections.try_recv().is_err());
    assert_eq!(reused_downloads(&fixture), [(1, false), (1, true)]);
    server.abort();
}

#[tokio::test]
async fn a_parked_session_that_fails_keepalive_is_closed() {
    let mut fixture = fixture(&[None, None]);
    set_timing(
        &fixture,
        SessionTiming {
            keepalive: Duration::from_millis(20),
            ..SessionTiming::default()
        },
    );
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    // This peer goes away after serving its one message.
    let (peer, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(peer)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(first).await.unwrap());
    server.await.unwrap();
    wait_until(|| parked(&fixture) == (false, false)).await;

    let second = fetch(&fixture, 1);
    let request = connection(&mut fixture).await;
    let (peer, release, server) = session(2, 7, RAW).await;
    assert!(request.send(Ok(peer)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(second).await.unwrap());
    server.await.unwrap();
    // The dead connection was found before it was needed: no wasted attempt.
    assert_eq!(reused_downloads(&fixture), [(1, false), (1, false)]);
}

#[tokio::test]
async fn a_parked_session_closes_once_its_idle_lifetime_ends() {
    let mut fixture = fixture(&[None]);
    set_timing(
        &fixture,
        SessionTiming {
            idle_ttl: Duration::from_millis(50),
            ..SessionTiming::default()
        },
    );
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (events, _observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_session(events).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_ready(&finished(first).await.unwrap());
    wait_until(|| parked(&fixture) == (false, false)).await;
    // Dropping the connection closes it, which ends the peer's command loop.
    timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn a_long_quiet_session_is_probed_before_reuse() {
    let mut fixture = fixture(&[None, None]);
    set_timing(
        &fixture,
        SessionTiming {
            probe_after: Duration::ZERO,
            ..SessionTiming::default()
        },
    );
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (events, mut observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_session(events).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_ready(&finished(first).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 1"));

    let second = fetch(&fixture, 1);
    assert_ready(&finished(second).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("NOOP"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 2"));
    assert!(fixture.connections.try_recv().is_err());
    assert_eq!(reused_downloads(&fixture), [(1, false), (1, true)]);
    server.abort();
}

#[tokio::test]
async fn a_failed_reuse_probe_reconnects_without_spending_an_attempt() {
    let mut fixture = fixture(&[None, None]);
    set_timing(
        &fixture,
        SessionTiming {
            probe_after: Duration::ZERO,
            ..SessionTiming::default()
        },
    );
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (peer, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(peer)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(first).await.unwrap());
    server.await.unwrap();

    let second = fetch(&fixture, 1);
    let request = connection(&mut fixture).await;
    let (peer, release, server) = session(2, 7, RAW).await;
    assert!(request.send(Ok(peer)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(second).await.unwrap());
    server.await.unwrap();
    assert_eq!(reused_downloads(&fixture), [(1, false), (1, false)]);
}

#[tokio::test]
async fn warming_parks_an_examined_session_that_the_next_download_reuses() {
    let mut fixture = fixture(&[None, None]);
    fixture.manager.warm_session(fixture.messages[0].clone());
    let request = connection(&mut fixture).await;
    let (events, mut observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_session(events).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    wait_until(|| {
        fixture
            .manager
            .shared
            .flights
            .lock()
            .unwrap()
            .idle_sessions
            .get(&fixture.account.id)
            .is_some_and(|idle| idle.selected == Some(("INBOX".into(), 7)))
    })
    .await;
    // Warming never downloads or changes a message.
    assert_eq!(state(&fixture, 0), BodyState::Missing);

    let first = fetch(&fixture, 0);
    assert_ready(&finished(first).await.unwrap());
    assert_eq!(next_besides_noop(&mut observed).await, "FETCH 1");
    assert!(fixture.connections.try_recv().is_err());
    assert_eq!(reused_downloads(&fixture), [(1, true)]);
    server.abort();
}

#[tokio::test]
async fn a_download_during_warm_up_waits_for_and_reuses_that_connection() {
    let mut fixture = fixture(&[None, None]);
    begin_warm_for(&fixture, 0).await;
    let request = connection(&mut fixture).await;
    // The warm-up holds the account's download gate while it connects.
    let first = fetch(&fixture, 1);
    assert!(
        timeout(Duration::from_millis(50), fixture.connections.recv())
            .await
            .is_err()
    );
    let (events, mut observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_session(events).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_ready(&finished(first).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(next_besides_noop(&mut observed).await, "FETCH 2");
    assert!(fixture.connections.try_recv().is_err());
    server.abort();
}

#[tokio::test]
async fn warming_is_skipped_when_nothing_needs_a_connection() {
    let mut fixture = fixture(&[None, None]);
    // A parked connection already exists after a download.
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (events, _observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_session(events).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_ready(&finished(first).await.unwrap());
    let task = |fixture: &Fixture| {
        fixture
            .manager
            .shared
            .flights
            .lock()
            .unwrap()
            .session_tasks
            .get(&fixture.account.id)
            .map(|(id, _)| *id)
    };
    let keeper = task(&fixture);
    assert!(keeper.is_some());
    begin_warm_for(&fixture, 1).await;
    assert_eq!(task(&fixture), keeper);
    server.abort();

    // Without a connection, a cached message with no missing neighbour is not
    // worth one either.
    {
        let mut service = fixture.service.lock().unwrap();
        fixture
            .manager
            .restart(&fixture.account.id, &mut service)
            .unwrap();
        let identity = service.body_identity(&fixture.messages[1]).unwrap();
        let blob = service.body_blobs().put(RAW).unwrap();
        let rendered = crate::mail::render::render(RAW, &identity.message_id).unwrap();
        assert!(service.body_begin(&identity).unwrap());
        assert!(
            service
                .body_commit_download(&identity, &blob, &rendered, false, false)
                .unwrap()
        );
    }
    assert_eq!(parked(&fixture), (false, false));
    begin_warm_for(&fixture, 1).await;
    assert_eq!(parked(&fixture), (false, false));
    assert!(fixture.connections.try_recv().is_err());
}

#[tokio::test]
async fn restart_cancels_a_warm_up_and_nothing_is_parked_afterwards() {
    let mut fixture = fixture(&[None]);
    begin_warm_for(&fixture, 0).await;
    let mut request = connection(&mut fixture).await;
    {
        let mut service = fixture.service.lock().unwrap();
        fixture
            .manager
            .restart(&fixture.account.id, &mut service)
            .unwrap();
    }
    timeout(Duration::from_secs(3), request.closed())
        .await
        .unwrap();
    assert_eq!(parked(&fixture), (false, false));
}

async fn reusable_snapshot_session(
    events: mpsc::UnboundedSender<String>,
    initial_visible_max: u32,
    visible_max_by_examine: Vec<u32>,
) -> (imap::Session, JoinHandle<()>) {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server
            .get_mut()
            .write_all(b"* OK synthetic\r\n")
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "LOGIN \"fixture\" \"synthetic-password\"").await;
        server
            .get_mut()
            .write_all(format!("{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "CAPABILITY").await;
        server
            .get_mut()
            .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let mut visible_max = initial_visible_max;
        let mut examines = 0usize;
        while let Ok(command) = read_command(&mut server).await {
            let Some((tag, value)) = command.trim_end().split_once(' ') else {
                break;
            };
            if value == "NOOP" {
                let _ = events.send("NOOP".into());
                server
                    .get_mut()
                    .write_all(format!("{tag} OK\r\n").as_bytes())
                    .await
                    .unwrap();
            } else if value == "EXAMINE \"INBOX\"" {
                if !visible_max_by_examine.is_empty() {
                    visible_max =
                        visible_max_by_examine[examines.min(visible_max_by_examine.len() - 1)];
                }
                examines += 1;
                let _ = events.send("EXAMINE".into());
                server
                    .get_mut()
                    .write_all(
                        format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes(),
                    )
                    .await
                    .unwrap();
            } else if let Some(rest) = value.strip_prefix("UID FETCH ") {
                let uid: u32 = rest
                    .split_ascii_whitespace()
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                let _ = events.send(format!("FETCH {uid}"));
                if uid <= visible_max {
                    let mut reply =
                        format!("* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n", RAW.len()).into_bytes();
                    reply.extend_from_slice(RAW);
                    reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
                    server.get_mut().write_all(&reply).await.unwrap();
                } else {
                    server
                        .get_mut()
                        .write_all(format!("{tag} OK\r\n").as_bytes())
                        .await
                        .unwrap();
                }
            } else {
                break;
            }
        }
    });
    let login = ImapLogin {
        host: "imap.example.test".into(),
        port: 993,
        tls: crate::accounts::types::TlsMode::Implicit,
        username: "fixture".into(),
        credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    };
    let session = imap::test_body_session(Box::new(client), &login)
        .await
        .unwrap();
    (session, server)
}

#[tokio::test]
async fn reused_selected_session_reexamines_before_marking_newly_arrived_uid_stale() {
    let mut fixture = fixture(&[None, None]);
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (events, mut observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_snapshot_session(events, 0, vec![1, 2]).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_ready(&finished(first).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 1"));

    // UID 2 arrived after the parked session's initial EXAMINE snapshot.
    // The first UID FETCH returns empty, triggering a re-EXAMINE and retry.
    let second = fetch(&fixture, 1);
    let result = finished(second).await.unwrap();
    assert_ready(&result);
    assert_eq!(result.body_failure, None);
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 2"));
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 2"));
    assert!(
        timeout(Duration::from_millis(25), observed.recv())
            .await
            .is_err()
    );
    assert!(fixture.connections.try_recv().is_err());

    let body_events: Vec<_> = fixture
        .diagnostics
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            crate::diagnostics::DiagnosticEvent::BodyFetch {
                outcome,
                attempts,
                session_reused,
                ..
            } => Some((*outcome, *attempts, *session_reused)),
            _ => None,
        })
        .collect();
    assert_eq!(
        body_events,
        [
            (BodyFetchOutcome::Downloaded, 1, false),
            (BodyFetchOutcome::Downloaded, 2, true),
        ]
    );
    assert!(
        fixture
            .manager
            .shared
            .flights
            .lock()
            .unwrap()
            .idle_sessions
            .get(&fixture.account.id)
            .is_some_and(|idle| idle.session.is_body_reusable())
    );
    server.abort();
}

#[tokio::test]
async fn reused_selected_session_marks_genuinely_missing_uid_stale_after_reexamine() {
    let mut fixture = fixture(&[None, None]);
    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    let (events, mut observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_snapshot_session(events, 0, vec![1, 1]).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_ready(&finished(first).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 1"));

    // UID 2 is still absent even after a fresh EXAMINE, so stale is authoritative.
    let second = fetch(&fixture, 1);
    let result = finished(second).await.unwrap();
    assert_eq!(result.summary.body_state, BodyState::Failed);
    assert_eq!(result.body_failure, Some(BodyFailureCode::Stale));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 2"));
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 2"));
    assert!(
        timeout(Duration::from_millis(25), observed.recv())
            .await
            .is_err()
    );
    assert!(fixture.connections.try_recv().is_err());
    let body_events: Vec<_> = fixture
        .diagnostics
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            crate::diagnostics::DiagnosticEvent::BodyFetch {
                outcome,
                attempts,
                session_reused,
                ..
            } => Some((*outcome, *attempts, *session_reused)),
            _ => None,
        })
        .collect();
    assert_eq!(
        body_events,
        [
            (BodyFetchOutcome::Downloaded, 1, false),
            (BodyFetchOutcome::Stale, 2, true),
        ]
    );
    assert!(
        fixture
            .manager
            .shared
            .flights
            .lock()
            .unwrap()
            .idle_sessions
            .get(&fixture.account.id)
            .is_some_and(|idle| idle.session.is_body_reusable())
    );
    server.abort();
}

#[tokio::test]
async fn neighbor_prefetch_reexamines_warm_session_without_poisoning_new_uid_stale() {
    let mut fixture = fixture(&[Some(RAW.len() as u32); 2]);
    {
        let db =
            rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
        for (idx, id) in fixture.messages.iter().enumerate() {
            db.execute(
                "UPDATE messages SET received_at = ?1 WHERE id = ?2",
                rusqlite::params![format!("2026-10-19T00:0{idx}:00.000Z"), id],
            )
            .unwrap();
        }
    }
    fixture
        .manager
        .set_offline_window(OfflineWindow::Days30, 1)
        .unwrap();

    // Park a warm session whose EXAMINE snapshot only knows UID 1, while
    // re-EXAMINE exposes newly arrived neighbor UID 2.
    let (events, mut observed) = mpsc::unbounded_channel();
    let (session, server) = reusable_snapshot_session(events, 1, vec![2]).await;
    fixture
        .manager
        .shared
        .flights
        .lock()
        .unwrap()
        .idle_sessions
        .insert(
            fixture.account.id.clone(),
            IdleBodySession {
                mailbox_source_id: fixture.account.mailbox_source_id.clone(),
                account_revision: fixture.account.revision,
                selected: Some(("INBOX".into(), 7)),
                last_used: Instant::now(),
                last_alive: Instant::now(),
                session,
            },
        );

    let (done_tx, mut done_rx) = mpsc::unbounded_channel();
    fixture
        .manager
        .prefetch_neighbors(fixture.messages[0].clone(), move |ids| {
            let _ = done_tx.send(ids);
        });

    let cached_ids = timeout(Duration::from_secs(3), done_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cached_ids, vec![fixture.messages[1].clone()]);
    assert_eq!(state(&fixture, 1), BodyState::Ready);
    let stored = fixture
        .service
        .lock()
        .unwrap()
        .get_email(&fixture.messages[1])
        .unwrap();
    assert_eq!(stored.body_failure, None);
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 2"));
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 2"));
    assert!(fixture.connections.try_recv().is_err());
    server.abort();
}

#[tokio::test]
async fn reused_selected_session_reexamines_oversize_partial_body_without_false_too_large() {
    const ATTACHMENT_OCTETS: u64 = 150 * 1024 * 1024;
    const HEADER: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <oversize-reexamine@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n";
    let structure = format!(
        "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 14 1 NIL NIL NIL)(\"APPLICATION\" \"PDF\" (\"NAME\" \"big.pdf\") NIL NIL \"BASE64\" {ATTACHMENT_OCTETS} NIL (\"ATTACHMENT\" (\"FILENAME\" \"big.pdf\")) NIL)\"MIXED\" (\"BOUNDARY\" \"outer\") NIL NIL)"
    );
    let oversize = u32::try_from(MAX_MESSAGE_BYTES + 1).unwrap();
    let mut fixture = fixture(&[None, Some(oversize)]);

    let (client, server_stream) = tokio::io::duplex(32 * 1024);
    let (events, mut observed) = mpsc::unbounded_channel();
    let structure_for_server = structure.clone();
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server_stream);
        server
            .get_mut()
            .write_all(b"* OK synthetic\r\n")
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "LOGIN \"fixture\" \"synthetic-password\"").await;
        server
            .get_mut()
            .write_all(format!("{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "CAPABILITY").await;
        server
            .get_mut()
            .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let mut visible_max = 0u32;
        let mut examines = 0usize;
        while let Ok(command) = read_command(&mut server).await {
            let Some((tag, value)) = command.trim_end().split_once(' ') else {
                break;
            };
            if value == "EXAMINE \"INBOX\"" {
                examines += 1;
                visible_max = if examines == 1 { 1 } else { 2 };
                let _ = events.send("EXAMINE".into());
                server
                    .get_mut()
                    .write_all(
                        format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes(),
                    )
                    .await
                    .unwrap();
            } else if let Some(rest) = value.strip_prefix("UID FETCH ") {
                let mut parts = rest.splitn(2, ' ');
                let uid: u32 = parts.next().unwrap().parse().unwrap();
                let attrs = parts.next().unwrap_or("");
                let _ = events.send(format!("FETCH {uid} {attrs}"));
                if uid > visible_max {
                    server
                        .get_mut()
                        .write_all(format!("{tag} OK\r\n").as_bytes())
                        .await
                        .unwrap();
                } else if attrs == "(UID BODYSTRUCTURE)" {
                    server
                        .get_mut()
                        .write_all(
                            format!(
                                "* 2 FETCH (UID {uid} BODYSTRUCTURE {structure_for_server})\r\n{tag} OK\r\n"
                            )
                            .as_bytes(),
                        )
                        .await
                        .unwrap();
                } else if attrs == "(UID BODY.PEEK[HEADER] BODY.PEEK[1])" {
                    let mut reply =
                        format!("* 2 FETCH (UID {uid} BODY[HEADER] {{{}}}\r\n", HEADER.len())
                            .into_bytes();
                    reply.extend_from_slice(HEADER);
                    reply.extend_from_slice(
                        format!(" BODY[1] {{14}}\r\nsynthetic body)\r\n{tag} OK\r\n").as_bytes(),
                    );
                    server.get_mut().write_all(&reply).await.unwrap();
                } else {
                    let mut reply =
                        format!("* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n", RAW.len()).into_bytes();
                    reply.extend_from_slice(RAW);
                    reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
                    server.get_mut().write_all(&reply).await.unwrap();
                }
            } else {
                break;
            }
        }
    });
    let login = ImapLogin {
        host: "imap.example.test".into(),
        port: 993,
        tls: crate::accounts::types::TlsMode::Implicit,
        username: "fixture".into(),
        credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    };
    let session = imap::test_body_session(Box::new(client), &login)
        .await
        .unwrap();

    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_ready(&finished(first).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(
        observed.recv().await.as_deref(),
        Some("FETCH 1 (UID BODY.PEEK[])")
    );

    // Oversize UID 2 arrived after snapshot 1: BODYSTRUCTURE returns empty OK,
    // which must trigger re-EXAMINE instead of falling through to BODY.PEEK[]
    // and permanently failing with BodyFailureCode::TooLarge.
    let second = fetch(&fixture, 1);
    let detail = finished(second).await.unwrap();
    assert_ready(&detail);
    assert_eq!(detail.body_failure, None);
    assert_eq!(
        observed.recv().await.as_deref(),
        Some("FETCH 2 (UID BODYSTRUCTURE)")
    );
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(
        observed.recv().await.as_deref(),
        Some("FETCH 2 (UID BODYSTRUCTURE)")
    );
    assert_eq!(
        observed.recv().await.as_deref(),
        Some("FETCH 2 (UID BODY.PEEK[HEADER] BODY.PEEK[1])")
    );
    assert!(fixture.connections.try_recv().is_err());
    let service = fixture.service.lock().unwrap();
    let identity = service.body_identity(&fixture.messages[1]).unwrap();
    assert!(service.body_is_partial(&identity).unwrap());
    server.abort();
}

#[tokio::test]
async fn reused_selected_session_reexamine_uidvalidity_mismatch_marks_stale_without_second_fetch() {
    let mut fixture = fixture(&[None, None]);
    let (client, server_stream) = tokio::io::duplex(16 * 1024);
    let (events, mut observed) = mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server_stream);
        server
            .get_mut()
            .write_all(b"* OK synthetic\r\n")
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "LOGIN \"fixture\" \"synthetic-password\"").await;
        server
            .get_mut()
            .write_all(format!("{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "CAPABILITY").await;
        server
            .get_mut()
            .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let mut examines = 0usize;
        while let Ok(command) = read_command(&mut server).await {
            let Some((tag, value)) = command.trim_end().split_once(' ') else {
                break;
            };
            if value == "EXAMINE \"INBOX\"" {
                examines += 1;
                let validity = if examines == 1 { 7 } else { 8 };
                let _ = events.send("EXAMINE".into());
                server
                    .get_mut()
                    .write_all(
                        format!("* OK [UIDVALIDITY {validity}]\r\n{tag} OK [READ-ONLY]\r\n")
                            .as_bytes(),
                    )
                    .await
                    .unwrap();
            } else if let Some(rest) = value.strip_prefix("UID FETCH ") {
                let uid: u32 = rest
                    .split_ascii_whitespace()
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                let _ = events.send(format!("FETCH {uid}"));
                if uid == 1 {
                    let mut reply =
                        format!("* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n", RAW.len()).into_bytes();
                    reply.extend_from_slice(RAW);
                    reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
                    server.get_mut().write_all(&reply).await.unwrap();
                } else {
                    server
                        .get_mut()
                        .write_all(format!("{tag} OK\r\n").as_bytes())
                        .await
                        .unwrap();
                }
            } else {
                break;
            }
        }
    });
    let login = ImapLogin {
        host: "imap.example.test".into(),
        port: 993,
        tls: crate::accounts::types::TlsMode::Implicit,
        username: "fixture".into(),
        credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    };
    let session = imap::test_body_session(Box::new(client), &login)
        .await
        .unwrap();

    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    assert!(request.send(Ok(session)).is_ok());
    assert_ready(&finished(first).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 1"));

    let second = fetch(&fixture, 1);
    let result = finished(second).await.unwrap();
    assert_eq!(result.summary.body_state, BodyState::Failed);
    assert_eq!(result.body_failure, Some(BodyFailureCode::Stale));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 2"));
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert!(
        timeout(Duration::from_millis(25), observed.recv())
            .await
            .is_err()
    );
    assert!(fixture.connections.try_recv().is_err());
    assert!(
        fixture
            .manager
            .shared
            .flights
            .lock()
            .unwrap()
            .idle_sessions
            .get(&fixture.account.id)
            .is_some_and(|idle| idle.selected.as_ref() == Some(&("INBOX".to_string(), 8)))
    );
    server.abort();
}

#[tokio::test]
async fn reused_selected_session_reexamine_disconnect_falls_back_to_fresh_connection() {
    let mut fixture = fixture(&[None, None]);
    let (client, server_stream) = tokio::io::duplex(16 * 1024);
    let (events, mut observed) = mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server_stream);
        server
            .get_mut()
            .write_all(b"* OK synthetic\r\n")
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "LOGIN \"fixture\" \"synthetic-password\"").await;
        server
            .get_mut()
            .write_all(format!("{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = tagged_command(&mut server, "CAPABILITY").await;
        server
            .get_mut()
            .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let mut examines = 0usize;
        while let Ok(command) = read_command(&mut server).await {
            let Some((tag, value)) = command.trim_end().split_once(' ') else {
                break;
            };
            if value == "EXAMINE \"INBOX\"" {
                examines += 1;
                let _ = events.send("EXAMINE".into());
                if examines == 1 {
                    server
                        .get_mut()
                        .write_all(
                            format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes(),
                        )
                        .await
                        .unwrap();
                } else {
                    // Simulate socket closing during re-EXAMINE.
                    break;
                }
            } else if let Some(rest) = value.strip_prefix("UID FETCH ") {
                let uid: u32 = rest
                    .split_ascii_whitespace()
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                let _ = events.send(format!("FETCH {uid}"));
                if uid == 1 {
                    let mut reply =
                        format!("* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n", RAW.len()).into_bytes();
                    reply.extend_from_slice(RAW);
                    reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
                    server.get_mut().write_all(&reply).await.unwrap();
                } else {
                    server
                        .get_mut()
                        .write_all(format!("{tag} OK\r\n").as_bytes())
                        .await
                        .unwrap();
                }
            } else {
                break;
            }
        }
    });
    let login = ImapLogin {
        host: "imap.example.test".into(),
        port: 993,
        tls: crate::accounts::types::TlsMode::Implicit,
        username: "fixture".into(),
        credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    };
    let first_session = imap::test_body_session(Box::new(client), &login)
        .await
        .unwrap();

    let first = fetch(&fixture, 0);
    let request = connection(&mut fixture).await;
    assert!(request.send(Ok(first_session)).is_ok());
    assert_ready(&finished(first).await.unwrap());
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 1"));

    // UID 2 fails during re-EXAMINE on the parked socket and must transparently
    // fall back to a fresh connection and succeed.
    let second = fetch(&fixture, 1);
    let fresh_request = connection(&mut fixture).await;
    let (fresh_session, release, fresh_peer) = session(2, 7, RAW).await;
    assert!(fresh_request.send(Ok(fresh_session)).is_ok());
    release.send(()).unwrap();
    let result = finished(second).await.unwrap();
    assert_ready(&result);
    assert_eq!(result.body_failure, None);
    fresh_peer.await.unwrap();
    server.await.unwrap();
    assert_eq!(observed.recv().await.as_deref(), Some("FETCH 2"));
    assert_eq!(observed.recv().await.as_deref(), Some("EXAMINE"));

    let body_events: Vec<_> = fixture
        .diagnostics
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            crate::diagnostics::DiagnosticEvent::BodyFetch {
                outcome,
                attempts,
                session_reused,
                ..
            } => Some((*outcome, *attempts, *session_reused)),
            _ => None,
        })
        .collect();
    assert_eq!(
        body_events,
        [
            (BodyFetchOutcome::Downloaded, 1, false),
            (BodyFetchOutcome::Downloaded, 3, false),
        ]
    );
}

#[tokio::test]
async fn opening_a_message_is_not_repeated_while_the_server_limits_sign_ins() {
    for (limited, attempts) in [(true, 1), (false, MAX_BODY_FETCH_ATTEMPTS)] {
        let mut fixture = fixture(&[Some(100)]);
        if limited {
            let service = fixture.service.lock().unwrap();
            let plan = service.sync_plan(&fixture.account.id).ok().unwrap();
            plan.sign_in.refuse();
        }
        let opening = fetch(&fixture, 0);
        for _ in 0..attempts {
            let connection = timeout(Duration::from_secs(5), fixture.connections.recv())
                .await
                .unwrap()
                .unwrap();
            let _ = connection.send(Err(ImapError::ServerBusy));
        }
        let detail = opening.await.unwrap().unwrap();
        assert_eq!(detail.body_failure, Some(BodyFailureCode::Network));
        assert!(fixture.connections.try_recv().is_err());
    }
}
#[tokio::test]
async fn cancelled_refresh_leaves_pending_download_and_new_reader_intact() {
    let mut f = fixture(&[None]);
    let id = f.messages[0].clone();
    let reader = fetch(&f, 0);
    let request = connection(&mut f).await;
    let (s, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(s)).is_ok());
    let mgr = f.manager.clone();
    let reload = tokio::spawn(async move { mgr.refetch(id).await });
    wait_until(|| {
        f.manager
            .shared
            .flights
            .lock()
            .unwrap()
            .messages
            .values()
            .count()
            == 2
    })
    .await;
    let before = state(&f, 0);
    reload.abort();
    let _ = reload.await;
    wait_until(|| {
        f.manager
            .shared
            .flights
            .lock()
            .unwrap()
            .messages
            .values()
            .count()
            == 1
    })
    .await;
    assert_eq!(before, BodyState::Fetching);
    assert_eq!(state(&f, 0), before);
    let joined = fetch(&f, 0);
    release.send(()).unwrap();
    let result = finished(reader).await;
    assert_ready(&finished(joined).await.unwrap());
    let _ = server.await;
    assert_ready(&result.unwrap());
}
async fn cancel_local_reader(retention: &str, restart: bool) {
    let mut f = fixture(&[None]);
    let job = fetch(&f, 0);
    let request = connection(&mut f).await;
    let (s, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(s)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(job).await.unwrap());
    server.await.unwrap();
    let db = rusqlite::Connection::open(f._directory.path().join("mailx.sqlite3")).unwrap();
    db.execute("UPDATE messages SET body_retention=?1", [retention])
        .unwrap();
    db.execute("UPDATE message_bodies SET sanitizer_version=0", [])
        .unwrap();
    let gate = f.manager.shared.rebuild_gate.clone();
    let guard = gate
        .acquire_many(LOCAL_REBUILD_CONCURRENCY as u32)
        .await
        .unwrap();
    let mgr = f.manager.clone();
    let id = f.messages[0].clone();
    let task = tokio::spawn(async move { mgr.refresh(id).await });
    wait_until(|| f.manager.has_cached_rebuild_in_flight(&f.messages[0])).await;
    task.abort();
    let _ = task.await;
    if restart {
        let mut svc = crate::accounts::lock_service(&f.service);
        f.manager.restart(&f.account.id, &mut svc).unwrap();
    }
    drop(guard);
    wait_until(|| f.manager.shared.flights.lock().unwrap().messages.is_empty()).await;
    let (s,active,raw):(String,i64,i64)=db.query_row("SELECT body_state,(SELECT COUNT(*) FROM body_inflight WHERE rebuilding=1),(SELECT COUNT(*) FROM message_bodies WHERE raw_size>0) FROM messages",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    let retry = f.manager.refresh(f.messages[0].clone()).await;
    assert_eq!((s.as_str(), active, raw), ("ready", 0, 1));
    assert!(retry.is_ok());
}
#[tokio::test]
async fn cancelled_authoritative_reader_finishes_rebuild_offline() {
    cancel_local_reader("authoritative", false).await
}
#[tokio::test]
async fn cancelled_pinned_reader_finishes_rebuild_offline() {
    cancel_local_reader("pinned", false).await
}

#[tokio::test]
async fn interrupted_rebuild_can_be_retried_after_restart() {
    for retention in ["pinned", "authoritative"] {
        cancel_local_reader(retention, true).await;
    }
}

#[tokio::test]
async fn cancelled_refresh_after_takeover_only_releases_its_own_download() {
    for succeeded in [false, true] {
        let mut f = fixture(&[None]);
        let reader = fetch(&f, 0);
        let request = connection(&mut f).await;
        let manager = f.manager.clone();
        let id = f.messages[0].clone();
        let reload = tokio::spawn(async move { manager.refetch(id).await });
        wait_until(|| {
            f.manager
                .shared
                .flights
                .lock()
                .unwrap()
                .messages
                .values()
                .count()
                == 2
        })
        .await;
        if succeeded {
            let (session, release, server) = session(1, 7, RAW).await;
            assert!(request.send(Ok(session)).is_ok());
            release.send(()).unwrap();
            server.await.unwrap();
        } else {
            assert!(
                request
                    .send(Err(ImapError::Authentication("fixture".into())))
                    .is_ok()
            );
        }
        let next = connection(&mut f).await;
        assert_eq!(
            state(&f, 0),
            if succeeded {
                BodyState::Ready
            } else {
                BodyState::Fetching
            }
        );
        reload.abort();
        let _ = reload.await;
        wait_until(|| f.manager.shared.flights.lock().unwrap().messages.is_empty()).await;
        drop(next);
        let _ = finished(reader).await;
        assert_eq!(
            state(&f, 0),
            if succeeded {
                BodyState::Ready
            } else {
                BodyState::Missing
            }
        );
        if succeeded {
            assert_ready(&finished(fetch(&f, 0)).await.unwrap());
        }
    }
}
