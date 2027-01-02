//! Scripted IMAP plus real temporary SQLite tests for the per-folder driver.

use super::*;
use crate::accounts::sync_plan::tests::{config, connection_update};
use crate::events::{CoreEvent, NewMail};
use crate::imap::{self, FolderStatus, ImapLogin};
use crate::mail::{EmailListQuery, FolderRole};
use crate::secrets::{SecretValue, test_support::MemorySecrets};
use crate::sync::cadence::{Activity, Cadence};
use crate::sync::folders::FolderRecord;
use crate::sync::messages::FolderMemory;
use serde_json::json;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

#[path = "connection_tests.rs"]
mod connections;

struct Fixture {
    _directory: TempDir,
    service: Arc<Mutex<AccountService>>,
    shared: Arc<Shared>,
    account_id: String,
    source: String,
    token: WorkerToken,
    events: Arc<Mutex<Vec<AccountSyncState>>>,
    new_mail: Arc<Mutex<Vec<NewMail>>>,
}

fn fixture() -> Fixture {
    fixture_with_config(config(json!({"kind":"direct"})))
}

fn fixture_with_config(account_config: serde_json::Value) -> Fixture {
    fixture_with(account_config, FolderRole::Inbox)
}

fn fixture_with(account_config: serde_json::Value, role: FolderRole) -> Fixture {
    let directory = TempDir::new().unwrap();
    let mut service =
        AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
    let account = service
        .create(
            serde_json::from_value(json!({
                "requestId": uuid::Uuid::new_v4().to_string(),
                "config": account_config
            }))
            .unwrap(),
        )
        .unwrap();
    service
        .store_folders(
            &account.id,
            &account.mailbox_source_id,
            &[FolderRecord {
                remote_name: "INBOX".into(),
                parent_remote_name: None,
                name: "INBOX".into(),
                delimiter: Some("/".into()),
                role,
                selectable: true,
                attributes: vec![],
                status: Some(FolderStatus {
                    messages: 2,
                    unseen: 2,
                    uid_next: Some(4),
                    uid_validity: Some(21),
                    highest_modseq: None,
                }),
            }],
        )
        .unwrap();
    let service = Arc::new(Mutex::new(service));
    let events = Arc::new(Mutex::new(Vec::new()));
    let new_mail = Arc::new(Mutex::new(Vec::new()));
    let observed = events.clone();
    let arrived = new_mail.clone();
    let shared = Arc::new(Shared {
        maintenance: None,
        readers: None,
        bodies: std::sync::Weak::new(),
        service: Arc::downgrade(&service),
        states: Mutex::new(HashMap::new()),
        global_sync_window: Mutex::new(crate::settings::SyncWindow::Days30),
        global_sync_interval: Mutex::new(crate::settings::SyncInterval::Minute1),
        focused_folders: Mutex::new(HashMap::new()),
        offline_notifier: Mutex::new(None),
        writer_wakers: Mutex::new(HashMap::new()),
        pending_single_shot_auth: Mutex::new(HashMap::new()),
        sign_ins: crate::accounts::lock_service(&service).sign_ins.clone(),
        events: Arc::new(move |event: &CoreEvent| match event {
            CoreEvent::Sync(state) => observed.lock().unwrap().push(state.clone()),
            CoreEvent::NewMail(mail) => arrived.lock().unwrap().push(mail.clone()),
            CoreEvent::FlagWriteBack(_)
            | CoreEvent::Deletions(_)
            | CoreEvent::Moves(_)
            | CoreEvent::Outbox(_)
            | CoreEvent::DraftChanged(_)
            | CoreEvent::SentCopies(_)
            | CoreEvent::Assistant(_)
            | CoreEvent::AssistantConversationsChanged(_)
            | CoreEvent::Previews(_)
            | CoreEvent::AccountRemoved(_)
            | CoreEvent::MailStateChanged(_)
            | CoreEvent::SnoozeDue(_)
            | CoreEvent::RemindersDue(_)
            | CoreEvent::Backfill(_)
            | CoreEvent::E2eeSync(_)
            | CoreEvent::OfflineDownload(_)
            | CoreEvent::FolderTransfer(_)
            | CoreEvent::BodyDownloadProgress(_) => {}
        }),
    });
    let token = WorkerToken {
        account_id: account.id.clone(),
        source: account.mailbox_source_id.clone(),
        backend: crate::accounts::backend::MailBackend::ImapSmtp,
        revision: account.revision,
        generation: 1,
    };
    shared.states.lock().unwrap().insert(
        account.id.clone(),
        AccountSyncState {
            account_id: account.id.clone(),
            mailbox_source_id: Some(account.mailbox_source_id.clone()),
            generation: 1,
            sequence: 0,
            folder_revision: 0,
            folders: vec![],
            phase: SyncPhase::Syncing,
            last_synced_at: None,
            failure: None,
            failure_since: None,
        },
    );
    Fixture {
        events,
        new_mail,
        token,
        _directory: directory,
        service,
        shared,
        account_id: account.id,
        source: account.mailbox_source_id,
    }
}

type Script = Vec<(String, String)>;

fn commands(validity: u32, uids: &[u32]) -> Script {
    let search = uids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    let mut script = vec![
        ("LOGIN ".into(), "{tag} OK authenticated\r\n".into()),
        (
            "CAPABILITY".into(),
            "* CAPABILITY IMAP4rev1\r\n{tag} OK capabilities\r\n".into(),
        ),
        (
            "STATUS ".into(),
            format!(
                "* STATUS INBOX (MESSAGES {} UNSEEN 0 UIDNEXT 100 UIDVALIDITY {validity})\r\n{{tag}} OK status\r\n",
                uids.len()
            ),
        ),
        (
            "EXAMINE ".into(),
            format!(
                "* {} EXISTS\r\n* OK [UIDVALIDITY {validity}] generation\r\n* OK [UIDNEXT 100] next\r\n{{tag}} OK [READ-ONLY] examined\r\n",
                uids.len()
            ),
        ),
        (
            "UID SEARCH SINCE ".into(),
            format!("* SEARCH {search}\r\n{{tag}} OK searched\r\n"),
        ),
    ];
    if !uids.is_empty() {
        script.push((
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK searched\r\n".into(),
        ));
    }
    script
}

fn header(uid: u32, subject: &str) -> String {
    header_with(uid, subject, "", chrono::Utc::now())
}

fn header_with(
    uid: u32,
    subject: &str,
    flags: &str,
    received: chrono::DateTime<chrono::Utc>,
) -> String {
    let date = received.format("%d-%b-%Y %H:%M:%S +0000");
    let bytes = format!(
        "From: Sender <sender@example.com>\r\nSubject: {subject}\r\nTo: lin@example.com\r\n\r\n"
    );
    format!(
        "* 1 FETCH (UID {uid} FLAGS ({flags}) INTERNALDATE \"{date}\" RFC822.SIZE 200 BODY[HEADER.FIELDS (DATE SUBJECT FROM TO CC REPLY-TO MESSAGE-ID CONTENT-TYPE CONTENT-DISPOSITION)] {{{}}}\r\n{bytes})\r\n",
        bytes.len()
    )
}

fn add_headers(script: &mut Script, headers: &[(u32, &str)]) {
    let response = headers
        .iter()
        .map(|(uid, subject)| header(*uid, subject))
        .collect::<String>();
    script.push(("UID FETCH ".into(), response + "{tag} OK fetched\r\n"));
}

async fn serve(stream: DuplexStream, script: Script) {
    let mut server = BufReader::new(stream);
    server
        .get_mut()
        .write_all(b"* OK synthetic IMAP\r\n")
        .await
        .unwrap();
    for (prefix, response) in script {
        let mut line = String::new();
        assert!(
            server.read_line(&mut line).await.unwrap() > 0,
            "missing command {prefix}"
        );
        let (tag, command) = line.trim_end().split_once(' ').unwrap();
        assert!(
            command.starts_with(&prefix),
            "expected {prefix}, got {command}"
        );
        assert!(!command.starts_with("SELECT") && !command.starts_with("STORE"));
        assert!(!command.contains(" BODY["), "header reads must use PEEK");
        server
            .get_mut()
            .write_all(response.replace("{tag}", tag).as_bytes())
            .await
            .unwrap();
    }
}

async fn run(fixture: &Fixture, script: Script, success: bool) -> Result<(), SyncError> {
    run_with(fixture, script, success, &mut FolderMemory::new())
        .await
        .0
}

/// Runs one folder round against `script`, returning the result and whether
/// visible data changed. `memory` carries STATUS snapshots between rounds.
async fn run_with(
    fixture: &Fixture,
    mut script: Script,
    success: bool,
    memory: &mut FolderMemory,
) -> (Result<(), SyncError>, bool) {
    if success {
        script.push(("LOGOUT".into(), "{tag} OK goodbye\r\n".into()));
    }
    let (client, server) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(serve(server, script));
    let endpoint = fixture
        .service
        .lock()
        .unwrap()
        .get(&fixture.account_id)
        .unwrap()
        .connection
        .imap_smtp()
        .unwrap()
        .0
        .clone();
    let login = ImapLogin {
        host: endpoint.host,
        port: 993,
        tls: crate::accounts::types::TlsMode::Implicit,
        username: "lin".into(),
        credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    };
    let mut session = imap::test_session(Box::new(client), &login).await.unwrap();
    let targets = fixture
        .service
        .lock()
        .unwrap()
        .sync_folders(&fixture.account_id, &fixture.source)
        .unwrap();
    fixture
        .shared
        .reconcile_targets(&fixture.token, &targets, false);
    let mut round = super::super::messages::FolderRound::default();
    let result = super::super::messages::sync_folder(
        &fixture.shared,
        &fixture.token,
        &targets[0].0,
        &targets[0].1,
        &mut session,
        memory,
        &mut round,
    )
    .await;
    let changed = round.changed;
    fixture
        .shared
        .announce(
            &fixture.token,
            &targets[0].0,
            round.stored,
            round.arrivals,
            round.rule_effects.notifications,
        )
        .await;
    if success {
        session.logout().await.unwrap();
    } else {
        drop(session);
    }
    server.await.unwrap();
    (result, changed)
}

#[tokio::test]
async fn initial_incremental_flags_deletion_and_generation_replacement() {
    let fixture = fixture();
    let mut first = commands(21, &[2, 3]);
    add_headers(&mut first, &[(2, "Old"), (3, "Kept")]);
    run(&fixture, first, true).await.unwrap();
    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.coverage.headers_complete);
    assert!(page.items.iter().all(|mail| !mail.is_read));
    let kept_id = page
        .items
        .iter()
        .find(|mail| mail.subject == "Kept")
        .unwrap()
        .id
        .clone();

    let mut second = commands(21, &[3, 4]);
    add_headers(&mut second, &[(4, "New")]);
    second.push((
        "UID FETCH 3 (UID FLAGS)".into(),
        "* 1 FETCH (UID 3 FLAGS (\\Seen \\Flagged))\r\n{tag} OK flags\r\n".into(),
    ));
    run(&fixture, second, true).await.unwrap();
    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(!page.items.iter().any(|mail| mail.subject == "Old"));
    let kept = page.items.iter().find(|mail| mail.id == kept_id).unwrap();
    assert!(kept.is_read && kept.is_starred);

    let mut third = commands(22, &[3]);
    add_headers(&mut third, &[(3, "New generation")]);
    run(&fixture, third, true).await.unwrap();
    let service = fixture.service.lock().unwrap();
    let page = service.list_emails(&EmailListQuery::default()).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].subject, "New generation");
    assert_ne!(page.items[0].id, kept_id);
    assert!(service.get_email(&kept_id).is_err());
}

#[tokio::test]
async fn zero_uid_validity_syncs_as_an_ordinary_generation() {
    // Some servers (Sina's category folders) report UIDVALIDITY 0.
    let fixture = fixture();
    let mut first = commands(0, &[2, 3]);
    add_headers(&mut first, &[(2, "First"), (3, "Kept")]);
    run(&fixture, first, true).await.unwrap();
    let list = || {
        fixture
            .service
            .lock()
            .unwrap()
            .list_emails(&EmailListQuery::default())
            .unwrap()
    };
    let page = list();
    assert_eq!(page.items.len(), 2);
    let kept_id = page
        .items
        .iter()
        .find(|mail| mail.subject == "Kept")
        .unwrap()
        .id
        .clone();

    // Still 0: an incremental round keeps the cached messages.
    let mut second = commands(0, &[3, 4]);
    add_headers(&mut second, &[(4, "New")]);
    second.push((
        "UID FETCH 3 (UID FLAGS)".into(),
        "* 1 FETCH (UID 3 FLAGS (\\Seen))\r\n{tag} OK flags\r\n".into(),
    ));
    run(&fixture, second, true).await.unwrap();
    let page = list();
    assert_eq!(page.items.len(), 2);
    assert!(
        page.items
            .iter()
            .any(|mail| mail.id == kept_id && mail.is_read)
    );

    // Leaving 0 is a generation change like any other.
    let mut third = commands(5, &[3]);
    add_headers(&mut third, &[(3, "Renumbered")]);
    run(&fixture, third, true).await.unwrap();
    let page = list();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].subject, "Renumbered");
    assert_ne!(page.items[0].id, kept_id);
}

fn fetched(headers: &[String]) -> (String, String) {
    (
        "UID FETCH ".into(),
        headers.concat() + "{tag} OK fetched\r\n",
    )
}

fn flags_of(uids: &[u32]) -> (String, String) {
    let lines: String = uids
        .iter()
        .map(|uid| format!("* 1 FETCH (UID {uid} FLAGS ())\r\n"))
        .collect();
    ("UID FETCH ".into(), lines + "{tag} OK flags\r\n")
}

fn arrivals(fixture: &Fixture) -> Vec<NewMail> {
    std::mem::take(&mut *fixture.new_mail.lock().unwrap())
}

#[tokio::test]
async fn arrival_evidence_distinguishes_rule_fallback_from_an_unmuted_message() {
    for failed in [false, true] {
        let mut fixture = fixture();
        let capture = Arc::new(ArrivalCapture::default());
        Arc::get_mut(&mut fixture.shared).unwrap().events = capture.clone();
        run(&fixture, commands(21, &[]), true).await.unwrap();
        if failed {
            // Shadow just the incoming-rule lookup on this temporary connection.
            fixture
                .service
                .lock()
                .unwrap()
                .storage()
                .db
                .execute_batch("CREATE TEMP TABLE mail_rules (id TEXT)")
                .unwrap();
        }
        let mut second = commands(21, &[1]);
        add_headers(&mut second, &[(1, "Welcome")]);
        run(&fixture, second, true).await.unwrap();
        let [(mail, source, verified)] = std::mem::take(&mut *capture.batches.lock().unwrap())
            .try_into()
            .unwrap_or_else(|_| panic!("expected exactly one batch"));
        assert_eq!(source, fixture.source);
        assert_eq!(verified, !failed);
        assert_eq!(mail.messages[0].subject, "Welcome");
        let payload = serde_json::to_value(&mail).unwrap();
        assert_eq!(payload.as_object().unwrap().len(), 4);
        assert!(payload.get("mailboxSourceId").is_none());
        assert!(payload.get("rulesFailed").is_none());

        let mut stale = fixture.token.clone();
        stale.source = "replaced-source".to_owned();
        fixture
            .shared
            .announce(
                &stale,
                "inbox",
                StoredMail::default(),
                mail.messages,
                Default::default(),
            )
            .await;
        assert!(capture.batches.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn arrival_evidence_distinguishes_category_and_main_list_fallbacks() {
    for columns in [
        "id, enabled, fold_in_focused",
        "id, enabled, mute_notifications",
    ] {
        let fixture = fixture();
        run(&fixture, commands(21, &[]), true).await.unwrap();
        let mut second = commands(21, &[1]);
        add_headers(&mut second, &[(1, "Welcome")]);
        run(&fixture, second, true).await.unwrap();
        let mail = arrivals(&fixture).pop().unwrap();
        let service = fixture.service.lock().unwrap();
        service
            .storage()
            .db
            .execute_batch(&format!(
                "CREATE TEMP TABLE mail_categories AS SELECT {columns} FROM main.mail_categories"
            ))
            .unwrap();
        let mut checks = crate::events::NotificationChecks::default();
        let (_, fallback) = service
            .prepare_inbox_arrivals(
                &mail.account_id,
                mail.account_name.clone(),
                mail.messages.clone(),
                &mut checks,
            )
            .unwrap();
        assert_eq!(fallback.unwrap(), mail);
        assert!(checks.unverified.contains(&mail.messages[0].email_id));
    }
}

#[tokio::test]
async fn only_unread_recent_inbox_mail_that_arrived_after_the_first_round_is_new() {
    let fixture = fixture();
    let now = chrono::Utc::now();
    // The first round finds what was already there: never new.
    let mut first = commands(21, &[2, 3]);
    add_headers(&mut first, &[(2, "Old"), (3, "Older")]);
    run(&fixture, first, true).await.unwrap();
    assert!(arrivals(&fixture).is_empty());

    // Then 4 (unread, just now), 5 (already read elsewhere) and 6 (sent days
    // ago, e.g. delivered late or found after being offline) arrive.
    let mut second = commands(21, &[2, 3, 4, 5, 6]);
    second.push(fetched(&[
        header_with(4, "Fresh", "", now),
        header_with(5, "Read on phone", "\\Seen", now),
        header_with(6, "Stale", "", now - chrono::Duration::days(3)),
    ]));
    second.push(flags_of(&[2, 3]));
    run(&fixture, second, true).await.unwrap();
    let found = arrivals(&fixture);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].account_id, fixture.account_id);
    assert_eq!(found[0].count, 1);
    assert_eq!(found[0].messages[0].subject, "Fresh");
    assert_eq!(found[0].messages[0].from.address, "sender@example.com");

    // Nothing new: nothing announced, even on a full round.
    let mut third = commands(21, &[2, 3, 4, 5, 6]);
    third.push(flags_of(&[2, 3, 4, 5, 6]));
    run(&fixture, third, true).await.unwrap();
    assert!(arrivals(&fixture).is_empty());
}

#[tokio::test]
async fn many_arrivals_are_one_event_with_every_candidate_newest_first() {
    let fixture = fixture();
    let now = chrono::Utc::now();
    let mut first = commands(21, &[2]);
    add_headers(&mut first, &[(2, "Old")]);
    run(&fixture, first, true).await.unwrap();

    let mut second = commands(21, &[2, 3, 4, 5, 6, 7]);
    second.push(fetched(
        &(3..=7)
            .map(|uid| {
                header_with(
                    uid,
                    &format!("M{uid}"),
                    "",
                    now - chrono::Duration::minutes(10 - i64::from(uid)),
                )
            })
            .collect::<Vec<_>>(),
    ));
    second.push(flags_of(&[2]));
    run(&fixture, second, true).await.unwrap();
    let found = arrivals(&fixture);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].count, 5);
    let subjects: Vec<_> = found[0]
        .messages
        .iter()
        .map(|m| m.subject.as_str())
        .collect();
    assert_eq!(subjects, ["M7", "M6", "M5", "M4", "M3"]);
}

#[tokio::test]
async fn a_rebuilt_folder_is_not_new_mail_but_an_empty_first_inbox_can_receive_some() {
    let fixture = fixture();
    // An empty inbox completes its first round with nothing stored...
    run(&fixture, commands(21, &[]), true).await.unwrap();
    // ...so the first message after that is new.
    let mut second = commands(21, &[1]);
    add_headers(&mut second, &[(1, "Welcome")]);
    run(&fixture, second, true).await.unwrap();
    assert_eq!(arrivals(&fixture)[0].messages[0].subject, "Welcome");

    // The server rebuilt the folder (new UIDVALIDITY): everything in it is
    // re-downloaded, none of it is new mail.
    let mut rebuilt = commands(22, &[1, 2]);
    add_headers(&mut rebuilt, &[(1, "Welcome"), (2, "Other")]);
    run(&fixture, rebuilt, true).await.unwrap();
    assert!(arrivals(&fixture).is_empty());
}

#[tokio::test]
async fn new_mail_outside_the_inbox_is_not_announced() {
    let fixture = fixture_with(config(json!({"kind":"direct"})), FolderRole::Junk);
    let mut first = commands(21, &[2]);
    add_headers(&mut first, &[(2, "Old")]);
    run(&fixture, first, true).await.unwrap();
    let mut second = commands(21, &[2, 3]);
    add_headers(&mut second, &[(3, "Spam")]);
    second.push(flags_of(&[2]));
    run(&fixture, second, true).await.unwrap();
    assert!(arrivals(&fixture).is_empty());
}

#[tokio::test]
async fn retry_after_a_failed_first_search_does_not_announce_history() {
    let fixture = fixture();
    let mut failed = commands(21, &[]);
    failed.last_mut().unwrap().1 = "{tag} NO search unavailable\r\n".into();
    assert!(run(&fixture, failed, false).await.is_err());
    let mut retry = commands(21, &[1]);
    add_headers(&mut retry, &[(1, "History")]);
    run(&fixture, retry, true).await.unwrap();
    assert!(arrivals(&fixture).is_empty());
}

#[tokio::test]
async fn search_failure_does_not_delete_cached_messages() {
    let fixture = fixture();
    let mut first = commands(21, &[2]);
    add_headers(&mut first, &[(2, "Preserved")]);
    run(&fixture, first, true).await.unwrap();
    let mut failed = commands(21, &[]);
    failed.last_mut().unwrap().1 = "{tag} NO search unavailable\r\n".into();
    assert!(run(&fixture, failed, false).await.is_err());
    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].subject, "Preserved");
}

#[tokio::test]
async fn search_without_enumeration_completes_for_an_explicitly_empty_folder() {
    let fixture = fixture();
    let mut script = commands(21, &[]);
    script.last_mut().unwrap().1 = "{tag} OK searched\r\n".into();
    run(&fixture, script, true).await.unwrap();

    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert!(page.items.is_empty());
    assert!(page.coverage.headers_complete);
}

#[tokio::test]
async fn search_without_enumeration_reads_as_no_matches_in_a_folder_with_mail() {
    // iCloud: a folder with mail answers a search with no matches by a bare
    // tagged OK, both for the window and for FLAGGED.
    let fixture = fixture();
    let mut first = commands(21, &[2]);
    first.last_mut().unwrap().1 = "{tag} OK SEARCH completed\r\n".into();
    add_headers(&mut first, &[(2, "Kept")]);
    run(&fixture, first, true).await.unwrap();

    let mut script = commands(21, &[2]);
    script.last_mut().unwrap().1 = "{tag} OK SEARCH completed\r\n".into();
    script.push((
        "UID FETCH 2 (UID FLAGS)".into(),
        "* 1 FETCH (UID 2 FLAGS ())\r\n{tag} OK\r\n".into(),
    ));
    run(&fixture, script, true).await.unwrap();
    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].subject, "Kept");

    // No window matches either: the folder still finishes its round.
    let mut script = commands(21, &[]);
    script[3].1 = "* 17 EXISTS\r\n* OK [UIDVALIDITY 21] generation\r\n* OK [UIDNEXT 100] next\r\n{tag} OK [READ-ONLY] examined\r\n".into();
    script.last_mut().unwrap().1 = "{tag} OK SEARCH completed\r\n".into();
    script.push((
        "UID SEARCH FLAGGED".into(),
        "{tag} OK SEARCH completed\r\n".into(),
    ));
    run(&fixture, script, true).await.unwrap();
}

#[tokio::test]
async fn search_without_enumeration_preserves_cache_when_the_folder_was_replaced() {
    let fixture = fixture();
    let mut first = commands(21, &[2]);
    add_headers(&mut first, &[(2, "Preserved")]);
    run(&fixture, first, true).await.unwrap();

    for search_response in [
        "* OK [UIDVALIDITY 22] generation\r\n{tag} OK searched\r\n",
        "{tag} OK [UIDVALIDITY 22] searched\r\n",
    ] {
        let mut script = commands(21, &[]);
        script[3].1 = "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] generation\r\n* OK [UIDNEXT 100] next\r\n{tag} OK [READ-ONLY] examined\r\n".into();
        script.last_mut().unwrap().1 = search_response.into();
        assert!(run(&fixture, script, false).await.is_err());

        let page = fixture
            .service
            .lock()
            .unwrap()
            .list_emails(&EmailListQuery::default())
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].subject, "Preserved");
    }
}

#[tokio::test]
async fn rejected_partial_fetch_is_not_committed_and_retries_cleanly() {
    let fixture = fixture();
    let mut failed = commands(21, &[2, 3]);
    failed.push((
        "UID FETCH ".into(),
        header(2, "Not committed") + "{tag} NO partial fetch failed\r\n",
    ));
    assert!(run(&fixture, failed, false).await.is_err());
    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert!(page.items.is_empty());
    assert!(!page.coverage.headers_complete);
    let mut retry = commands(21, &[2, 3]);
    add_headers(&mut retry, &[(2, "Recovered 2"), (3, "Recovered 3")]);
    run(&fixture, retry, true).await.unwrap();
    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.coverage.headers_complete);
}

#[tokio::test]
async fn missing_header_for_a_live_uid_keeps_coverage_incomplete() {
    let fixture = fixture();
    let mut first = commands(21, &[2, 3]);
    add_headers(&mut first, &[(3, "Survivor")]);
    first.push((
        "UID SEARCH UID 2".into(),
        "* SEARCH 2\r\n{tag} OK searched\r\n".into(),
    ));
    assert!(matches!(
        run(&fixture, first, false).await,
        Err(SyncError::Imap(crate::imap::ImapError::Mailbox(_)))
    ));
    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(!page.coverage.headers_complete);
    let mut retry = commands(21, &[3]);
    retry.push((
        "UID FETCH 3 (UID FLAGS)".into(),
        "* 1 FETCH (UID 3 FLAGS ())\r\n{tag} OK flags\r\n".into(),
    ));
    run(&fixture, retry, true).await.unwrap();
    assert!(
        fixture
            .service
            .lock()
            .unwrap()
            .list_emails(&EmailListQuery::default())
            .unwrap()
            .coverage
            .headers_complete
    );
}

#[tokio::test]
async fn stale_unread_search_uids_do_not_block_later_header_batches() {
    let fixture = fixture();
    let stale = (201..=400)
        .map(|uid| uid.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let mut script = commands(21, &[2]);
    script[2].1 =
        "* STATUS INBOX (MESSAGES 202 UNSEEN 201 UIDNEXT 401 UIDVALIDITY 21)\r\n{tag} OK\r\n"
            .into();
    script[3].1 =
        "* 202 EXISTS\r\n* OK [UIDVALIDITY 21] current\r\n* OK [UIDNEXT 401] next\r\n{tag} OK\r\n"
            .into();
    script.extend([
        (
            "UID SEARCH UNSEEN".into(),
            format!("* SEARCH 50 {stale}\r\n{{tag}} OK searched\r\n"),
        ),
        (
            "UID FETCH 201:400 (UID FLAGS INTERNALDATE".into(),
            "{tag} OK no matching UIDs\r\n".into(),
        ),
        (
            "UID SEARCH UID 201:400".into(),
            "{tag} OK no matching UIDs\r\n".into(),
        ),
        (
            "UID FETCH 2,50 (UID FLAGS INTERNALDATE".into(),
            header(2, "Recent") + &header(50, "Older unread") + "{tag} OK fetched\r\n",
        ),
    ]);
    run(&fixture, script, true).await.unwrap();
    let service = fixture.service.lock().unwrap();
    let page = service.list_emails(&EmailListQuery::default()).unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.coverage.headers_complete);
}

#[tokio::test]
async fn impossible_unread_search_is_filtered_before_the_limit_and_cached_flags_are_rechecked() {
    let fixture = fixture();
    let old_time = chrono::Utc::now() - chrono::Duration::days(90);
    let mut seed = commands(21, &[60, 300]);
    seed.push(fetched(&[
        header_with(300, "Vanished", "", old_time),
        header_with(60, "Read remotely", "", old_time),
    ]));
    run(&fixture, seed, true).await.unwrap();

    let stale = (201..=1002)
        .map(|uid| uid.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let mut script = commands(21, &[2]);
    script[2].1 =
        "* STATUS INBOX (MESSAGES 3 UNSEEN 1 UIDNEXT 1003 UIDVALIDITY 21)\r\n{tag} OK\r\n".into();
    script[3].1 =
        "* 3 EXISTS\r\n* OK [UIDVALIDITY 21] current\r\n* OK [UIDNEXT 1003] next\r\n{tag} OK\r\n"
            .into();
    script.extend([
        (
            "UID SEARCH UNSEEN".into(),
            format!("* SEARCH 50 60 {stale}\r\n{{tag}} OK searched\r\n"),
        ),
        (
            "UID SEARCH UID 50,60,201:698".into(),
            // Both 50 and 60 still exist (2 candidates != STATUS UNSEEN 1),
            // while 60 is actually \Seen remotely and 300 has vanished.
            "* SEARCH 50 60\r\n{tag} OK searched\r\n".into(),
        ),
        (
            "UID SEARCH UID 699:1002".into(),
            "{tag} OK no matching UIDs\r\n".into(),
        ),
        (
            "UID FETCH 2,50 (UID FLAGS INTERNALDATE".into(),
            header_with(2, "Recent", "\\Seen", chrono::Utc::now())
                + &header_with(50, "Older unread", "", old_time)
                + "{tag} OK fetched\r\n",
        ),
        (
            "UID FETCH 60,300 (UID FLAGS)".into(),
            "* 1 FETCH (UID 60 FLAGS (\\Seen))\r\n{tag} OK flags\r\n".into(),
        ),
        (
            "UID SEARCH UID 300".into(),
            "{tag} OK no matching UIDs\r\n".into(),
        ),
    ]);
    run(&fixture, script, true).await.unwrap();
    let service = fixture.service.lock().unwrap();
    let page = service.list_emails(&EmailListQuery::default()).unwrap();
    assert_eq!(page.items.len(), 3);
    assert!(
        page.items
            .iter()
            .any(|item| item.subject == "Older unread" && !item.is_read)
    );
    assert!(
        page.items
            .iter()
            .any(|item| item.subject == "Read remotely" && item.is_read)
    );
    assert!(page.items.iter().all(|item| item.subject != "Vanished"));
    assert!(page.coverage.headers_complete);
    assert_eq!(
        service.mail_folders(&fixture.account_id).unwrap()[0].unread_count,
        1
    );
}

#[tokio::test]
async fn rejected_uid_recheck_for_impossible_unread_search_still_syncs_ordinary_window() {
    let fixture = fixture();
    let mut script = commands(21, &[2]);
    script[2].1 =
        "* STATUS INBOX (MESSAGES 2 UNSEEN 1 UIDNEXT 300 UIDVALIDITY 21)\r\n{tag} OK\r\n".into();
    script[3].1 =
        "* 2 EXISTS\r\n* OK [UIDVALIDITY 21] current\r\n* OK [UIDNEXT 300] next\r\n{tag} OK\r\n"
            .into();
    script.extend([
        (
            "UID SEARCH UNSEEN".into(),
            "* SEARCH 50 201 202\r\n{tag} OK searched\r\n".into(),
        ),
        (
            "UID SEARCH UID 50,201:202".into(),
            "{tag} NO UID search unsupported\r\n".into(),
        ),
        (
            "UID FETCH 2 (UID FLAGS INTERNALDATE".into(),
            header(2, "Recent") + "{tag} OK fetched\r\n",
        ),
    ]);
    run(&fixture, script, true).await.unwrap();
    let service = fixture.service.lock().unwrap();
    let page = service.list_emails(&EmailListQuery::default()).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].subject, "Recent");
    assert!(page.coverage.headers_complete);
    assert_eq!(
        service.mail_folders(&fixture.account_id).unwrap()[0].unread_count,
        1
    );
}

#[tokio::test]
async fn status_fallback_impossible_unread_search_uses_filtered_count_within_exists() {
    let fixture = fixture();
    let old_time = chrono::Utc::now() - chrono::Duration::days(90);
    let mut script = commands(21, &[2]);
    script[2].1 =
        "* STATUS \"???\" (MESSAGES 999 UNSEEN 888 UIDNEXT 999 UIDVALIDITY 999)\r\n{tag} OK\r\n"
            .into();
    script[3].1 =
        "* 2 EXISTS\r\n* OK [UIDVALIDITY 21] current\r\n* OK [UIDNEXT 300] next\r\n{tag} OK\r\n"
            .into();
    script.insert(
        4,
        (
            "UID SEARCH UNSEEN".into(),
            "* SEARCH 50 201 202\r\n{tag} OK searched\r\n".into(),
        ),
    );
    script.extend([
        (
            "UID SEARCH UID 50,201:202".into(),
            "* SEARCH 50\r\n{tag} OK searched\r\n".into(),
        ),
        (
            "UID FETCH 2,50 (UID FLAGS INTERNALDATE".into(),
            header_with(2, "Recent", "\\Seen", chrono::Utc::now())
                + &header_with(50, "Older unread", "", old_time)
                + "{tag} OK fetched\r\n",
        ),
    ]);
    run(&fixture, script, true).await.unwrap();
    let service = fixture.service.lock().unwrap();
    let page = service.list_emails(&EmailListQuery::default()).unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.coverage.headers_complete);
    let folder = &service.mail_folders(&fixture.account_id).unwrap()[0];
    assert_eq!((folder.total_count, folder.unread_count), (2, 1));
}

#[tokio::test]
async fn generation_change_during_header_recheck_keeps_coverage_incomplete() {
    for response in [
        "{tag} OK [UIDVALIDITY 22] new generation\r\n",
        "* OK [UIDVALIDITY 22] new generation\r\n* SEARCH\r\n{tag} OK searched\r\n",
    ] {
        let fixture = fixture();
        let mut script = commands(21, &[2, 3]);
        add_headers(&mut script, &[(3, "Survivor")]);
        script.push(("UID SEARCH UID 2".into(), response.into()));
        assert!(matches!(
            run(&fixture, script, false).await,
            Err(SyncError::Imap(crate::imap::ImapError::Mailbox(ref message)))
                if message == "UIDVALIDITY changed during UID search"
        ));
        let service = fixture.service.lock().unwrap();
        let page = service.list_emails(&EmailListQuery::default()).unwrap();
        assert!(!page.coverage.headers_complete);
    }
}

#[tokio::test]
async fn short_flag_fetch_retries_live_uids_and_removes_confirmed_missing_uids() {
    let fixture = fixture();
    let mut first = commands(21, &[2, 3, 4]);
    add_headers(
        &mut first,
        &[(2, "Removed"), (3, "Recovered"), (4, "Returned")],
    );
    run(&fixture, first, true).await.unwrap();

    let mut second = commands(21, &[2, 3, 4]);
    second.extend([
        (
            "UID FETCH 2:4 (UID FLAGS)".into(),
            "* 1 FETCH (UID 4 FLAGS (\\Seen))\r\n{tag} OK flags\r\n".into(),
        ),
        (
            "UID SEARCH UID 2:3".into(),
            "* SEARCH 3\r\n{tag} OK searched\r\n".into(),
        ),
        (
            "UID FETCH 3 (UID FLAGS)".into(),
            "* 2 FETCH (UID 3 FLAGS (\\Seen))\r\n{tag} OK flags\r\n".into(),
        ),
    ]);
    run(&fixture, second, true).await.unwrap();

    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert!(page.coverage.headers_complete);
    assert_eq!(page.items.len(), 2);
    assert!(page.items.iter().all(|mail| mail.is_read));
    assert!(page.items.iter().any(|mail| mail.subject == "Recovered"));
    assert!(page.items.iter().any(|mail| mail.subject == "Returned"));
}

#[tokio::test]
async fn unresolved_flags_keep_last_known_state_and_the_folder_still_completes() {
    let fixture = fixture();
    let uids: Vec<u32> = (1..=501).rev().collect();
    let mut first = commands(21, &uids);
    let now = chrono::Utc::now();
    for batch in uids.chunks(200) {
        first.push(fetched(
            &batch
                .iter()
                .map(|&uid| match uid {
                    1 => header_with(uid, "Later batch", "", now),
                    501 => header_with(uid, "Unresolved", "\\Seen", now),
                    _ => header_with(uid, "Other", "", now - chrono::Duration::minutes(1)),
                })
                .collect::<Vec<_>>(),
        ));
    }
    run(&fixture, first, true).await.unwrap();

    let mut second = commands(21, &uids);
    let live: Vec<_> = (476..=501).map(|uid| uid.to_string()).collect();
    second.extend([
        (
            "UID FETCH 2:501 (UID FLAGS)".into(),
            flags_of(&(2..=475).collect::<Vec<_>>()).1,
        ),
        (
            "UID SEARCH UID 476:501".into(),
            format!("* SEARCH {}\r\n{{tag}} OK searched\r\n", live.join(" ")),
        ),
        (
            "UID FETCH 476:500 (UID FLAGS)".into(),
            flags_of(&(476..=500).collect::<Vec<_>>()).1,
        ),
        (
            "UID FETCH 501 (UID FLAGS)".into(),
            "{tag} OK omitted\r\n".into(),
        ),
        (
            "UID FETCH 1 (UID FLAGS)".into(),
            "* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n{tag} OK flags\r\n".into(),
        ),
    ]);
    // A folder the server will not fully answer does not fail the whole round
    // (2925 answers every flags fetch with nothing): it completes, and the mails
    // whose flags are unknown keep their last known state.
    run(&fixture, second, false).await.unwrap();
    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert!(page.coverage.headers_complete);
    for subject in ["Unresolved", "Later batch"] {
        let mail = page
            .items
            .iter()
            .find(|mail| mail.subject == subject)
            .unwrap();
        assert!(mail.is_read, "{subject}");
    }
}

#[tokio::test]
async fn unsuccessful_targeted_search_preserves_cached_messages_and_flags() {
    for response in [
        "{tag} NO search unavailable\r\n",
        "* SEARCH 5\r\n{tag} OK searched\r\n",
    ] {
        let fixture = fixture();
        let mut first = commands(21, &[2]);
        first.push(fetched(&[header_with(
            2,
            "Preserved",
            "\\Seen",
            chrono::Utc::now(),
        )]));
        run(&fixture, first, true).await.unwrap();

        let mut second = commands(21, &[2]);
        second.extend([
            (
                "UID FETCH 2 (UID FLAGS)".into(),
                "* 1 FETCH (FLAGS ())\r\n{tag} OK omitted\r\n".into(),
            ),
            ("UID SEARCH UID 2".into(), response.into()),
        ]);
        assert!(run(&fixture, second, false).await.is_err());

        let page = fixture
            .service
            .lock()
            .unwrap()
            .list_emails(&EmailListQuery::default())
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].subject, "Preserved");
        assert!(page.items[0].is_read);
        assert!(!page.coverage.headers_complete);
    }
}

fn replace_targets(fixture: &Fixture, names: &[(&str, bool)]) -> Vec<(String, String)> {
    let mut service = fixture.service.lock().unwrap();
    let records: Vec<_> = names
        .iter()
        .map(|(name, selectable)| FolderRecord {
            remote_name: (*name).into(),
            parent_remote_name: None,
            name: (*name).into(),
            delimiter: Some("/".into()),
            role: if *name == "INBOX" {
                FolderRole::Inbox
            } else {
                FolderRole::Other
            },
            selectable: *selectable,
            attributes: vec![],
            status: None,
        })
        .collect();
    service
        .store_folders(&fixture.account_id, &fixture.source, &records)
        .unwrap();
    let targets = service
        .sync_folders(&fixture.account_id, &fixture.source)
        .unwrap();
    fixture
        .shared
        .reconcile_targets(&fixture.token, &targets, true);
    targets
}

fn authenticate_commands() -> Script {
    commands(1, &[]).into_iter().take(2).collect()
}

fn folder_commands(name: &str, validity: u32, uids: &[u32]) -> Script {
    let quoted = format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""));
    if !crate::imap::atom_safe_mailbox(name) {
        // A name that cannot travel as one atom is opened instead of asked for
        // its status, exactly as the client does.
        let search = uids
            .iter()
            .map(|uid| uid.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let mut script: Script = vec![
            (
                format!("EXAMINE {quoted}"),
                format!(
                    "* {} EXISTS\r\n* OK [UIDVALIDITY {validity}] generation\r\n* OK [UIDNEXT 100] next\r\n{{tag}} OK [READ-ONLY] examined\r\n",
                    uids.len()
                ),
            ),
            (
                "UID SEARCH UNSEEN".into(),
                "* SEARCH\r\n{tag} OK searched\r\n".into(),
            ),
            (
                "UID SEARCH SINCE ".into(),
                format!("* SEARCH {search}\r\n{{tag}} OK searched\r\n"),
            ),
        ];
        if !uids.is_empty() {
            script.push((
                "UID SEARCH FLAGGED".into(),
                "* SEARCH\r\n{tag} OK searched\r\n".into(),
            ));
        }
        return script;
    }
    let mut script: Script = commands(validity, uids).into_iter().skip(2).collect();
    script[0].0 = format!("STATUS {quoted} ");
    script[0].1 = script[0]
        .1
        .replace("STATUS INBOX ", &format!("STATUS {quoted} "));
    script[1].0 = format!("EXAMINE {quoted}");
    script
}

async fn scripted_session(script: Script) -> (Session, JoinHandle<()>) {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(serve(server, script));
    let login = ImapLogin {
        host: "imap.example.com".into(),
        port: 993,
        tls: crate::accounts::types::TlsMode::Implicit,
        username: "lin".into(),
        credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    };
    let session = imap::test_session(Box::new(client), &login).await.unwrap();
    (session, server)
}

#[tokio::test]
async fn list_only_discovery_reaches_all_selectable_roles_and_skips_containers() {
    let fixture = fixture();
    // Start with no directory cache: LIST alone must establish selectable
    // targets, while their counts remain unknown until the individual STATUS.
    fixture
        .service
        .lock()
        .unwrap()
        .store_folders(&fixture.account_id, &fixture.source, &[])
        .unwrap();
    let names = [
        "INBOX",
        "Archive",
        "Drafts",
        "Empty",
        "Junk",
        "Projects/&XfJT0ZAB-",
        "Sent Items",
        "Trash",
    ];
    let mut script = authenticate_commands();
    script.push((
        "LIST \"\" *".into(),
        concat!(
            "* LIST () \"/\" INBOX\r\n",
            "* LIST (\\Noselect \\Sent) \"/\" Legacy\r\n",
            "* LIST (\\Sent) \"/\" \"Sent Items\"\r\n",
            "* LIST (\\Drafts) \"/\" Drafts\r\n",
            "* LIST (\\Archive) \"/\" Archive\r\n",
            "* LIST (\\Junk) \"/\" Junk\r\n",
            "* LIST (\\Trash) \"/\" Trash\r\n",
            "* LIST (\\Noselect \\HasChildren) \"/\" Projects\r\n",
            "* LIST () \"/\" \"Projects/&XfJT0ZAB-\"\r\n",
            "* LIST () \"/\" Empty\r\n",
            "* LIST (\\NonExistent) \"/\" Missing\r\n",
            "{tag} OK complete listing\r\n",
        )
        .into(),
    ));
    for name in names {
        let uids: &[u32] = if name == "Empty" { &[] } else { &[7] };
        script.extend(folder_commands(name, 21, uids));
        if !uids.is_empty() {
            add_headers(&mut script, &[(7, name)]);
        }
    }
    script.push(("LOGOUT".into(), "{tag} OK\r\n".into()));
    let (mut session, server) = scripted_session(script).await;
    let remote = session.mail_folders().await.unwrap();
    assert_eq!(remote.len(), 11);
    assert!(remote.iter().all(|folder| folder.status.is_none()));
    let records = folders::interpret(&remote);
    let targets = {
        let mut service = fixture.service.lock().unwrap();
        assert!(
            service
                .store_folders(&fixture.account_id, &fixture.source, &records)
                .unwrap()
        );
        let stored = service.mail_folders(&fixture.account_id).unwrap();
        assert_eq!(stored.iter().filter(|folder| folder.selectable).count(), 8);
        assert!(stored.iter().all(|folder| !folder.counts_known));
        for role in [
            FolderRole::Inbox,
            FolderRole::Sent,
            FolderRole::Drafts,
            FolderRole::Archive,
            FolderRole::Junk,
            FolderRole::Trash,
        ] {
            assert_eq!(
                stored
                    .iter()
                    .filter(|folder| folder.role == role && folder.selectable)
                    .count(),
                1
            );
        }
        let parent = stored
            .iter()
            .find(|folder| folder.name == "Projects")
            .unwrap();
        let child = stored
            .iter()
            .find(|folder| folder.name == "已发送")
            .unwrap();
        assert!(!parent.selectable);
        assert!(child.selectable);
        assert_eq!(child.parent_id.as_deref(), Some(parent.id.as_str()));
        assert_eq!(child.role, FolderRole::Other);
        assert!(
            !service
                .list_emails(&EmailListQuery::default())
                .unwrap()
                .coverage
                .headers_complete
        );
        service
            .sync_folders(&fixture.account_id, &fixture.source)
            .unwrap()
    };
    assert_eq!(
        targets
            .iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>(),
        names
    );
    fixture
        .shared
        .reconcile_targets(&fixture.token, &targets, true);
    assert!(matches!(
        sync_targets(
            &fixture.shared,
            &fixture.token,
            targets.clone(),
            session,
            &mut FolderMemory::new(),
            None,
            || async { Err(ImapError::Timeout) }
        )
        .await,
        Outcome::Synced
    ));
    server.await.unwrap();

    let service = fixture.service.lock().unwrap();
    let stored = service.mail_folders(&fixture.account_id).unwrap();
    for folder in &stored {
        assert_eq!(folder.counts_known, folder.selectable);
    }
    let page = service.list_emails(&EmailListQuery::default()).unwrap();
    assert_eq!(page.items.len(), 7);
    assert!(page.coverage.headers_complete);
    for (folder_id, name) in &targets {
        let page = service
            .list_emails(&EmailListQuery {
                folder_id: Some(folder_id.clone()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.items.len(), usize::from(name != "Empty"));
        assert!(page.coverage.headers_complete);
    }
    let inbox = service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(inbox.items.len(), 1);
    assert_eq!(inbox.items[0].subject, "INBOX");
    let states = fixture.shared.states.lock().unwrap();
    let folders = &states[&fixture.account_id].folders;
    assert_eq!(folders.len(), 8);
    assert!(
        folders
            .iter()
            .all(|folder| folder.phase == FolderSyncPhase::Idle)
    );
}

#[tokio::test]
async fn every_completed_folder_rejection_continues_on_the_same_connection() {
    // STATUS, EXAMINE, SEARCH, header FETCH and flags FETCH each reject a
    // complete command; the second folder must still succeed without reconnect.
    for rejected_step in 0..5 {
        let fixture = fixture();
        if rejected_step == 4 {
            let mut existing = commands(21, &[2]);
            add_headers(&mut existing, &[(2, "Cached")]);
            run(&fixture, existing, true).await.unwrap();
        }
        let targets = replace_targets(
            &fixture,
            &[("Later", true), ("INBOX", true), ("Container", false)],
        );
        assert_eq!(targets[0].1, "INBOX");
        let mut script = authenticate_commands();
        let mut inbox = folder_commands("INBOX", 21, &[2]);
        if rejected_step >= 3 {
            inbox.push((
                "UID FETCH ".into(),
                header(2, "Must not commit") + "{tag} OK\r\n",
            ));
        }
        let index = if rejected_step >= 3 { 4 } else { rejected_step };
        // A rejected STATUS now falls back to EXAMINE for the same folder, so
        // that case rejects both commands before the folder gives up.
        let fallback = rejected_step == 0;
        inbox.truncate(index + if fallback { 2 } else { 1 });
        inbox[index].1 = if rejected_step >= 3 {
            header(2, "Must not commit") + "{tag} NO private rejected contents\r\n"
        } else {
            "{tag} NO private rejected contents\r\n".into()
        };
        if fallback {
            inbox[index + 1].1 = "{tag} NO private rejected contents\r\n".into();
        }
        if rejected_step == 4 {
            // A rejected flags FETCH probes UID SEARCH on the same connection to
            // distinguish an expunged UID from a genuine folder rejection.
            inbox.push((
                "UID SEARCH UID 2".into(),
                "* SEARCH 2\r\n{tag} OK\r\n".into(),
            ));
        }
        script.extend(inbox);
        script.extend(folder_commands("Later", 21, &[2]));
        add_headers(&mut script, &[(2, "Later mail")]);
        script.push(("LOGOUT".into(), "{tag} OK\r\n".into()));
        let (session, server) = scripted_session(script).await;
        let result = sync_targets(
            &fixture.shared,
            &fixture.token,
            targets.clone(),
            session,
            &mut FolderMemory::new(),
            None,
            || async {
                panic!("completed rejection must not reconnect");
                #[allow(unreachable_code)]
                Err(ImapError::Timeout)
            },
        )
        .await;
        assert!(matches!(result, Outcome::Partial(_)));
        server.await.unwrap();
        let page = fixture
            .service
            .lock()
            .unwrap()
            .list_emails(&EmailListQuery::default())
            .unwrap();
        assert!(page.items.iter().any(|mail| mail.subject == "Later mail"));
        assert!(
            !page
                .items
                .iter()
                .any(|mail| mail.subject == "Must not commit")
        );
        let states = fixture.shared.states.lock().unwrap();
        let state = &states[&fixture.account_id];
        assert_eq!(state.folders.len(), 2);
        assert_eq!(state.folders[0].phase, FolderSyncPhase::Failed);
        assert_eq!(state.folders[1].phase, FolderSyncPhase::Idle);
        assert!(
            !state.folders[0]
                .failure
                .as_ref()
                .unwrap()
                .detail
                .as_ref()
                .unwrap()
                .contains("private")
        );
        assert!(state.folders.iter().all(|folder| folder.data_revision > 0));
    }
}

#[tokio::test]
async fn a_rejected_folder_command_is_attributed_without_server_text() {
    use crate::diagnostics::{DiagnosticEvent, DiagnosticSink};

    let fixture = fixture();
    let targets = replace_targets(&fixture, &[("INBOX", true)]);
    let mut script = authenticate_commands();
    let mut inbox = folder_commands("INBOX", 21, &[2]);
    // STATUS and its EXAMINE fallback are both rejected, so the folder fails.
    inbox.truncate(2);
    inbox[0].1 = "{tag} NO private rejected contents\r\n".into();
    inbox[1].1 = "{tag} BAD private rejected contents\r\n".into();
    script.extend(inbox);
    script.push(("LOGOUT".into(), "{tag} OK\r\n".into()));
    let (session, server) = scripted_session(script).await;

    let records = Arc::new(Mutex::new(Vec::new()));
    let sink: DiagnosticSink = {
        let records = records.clone();
        Arc::new(move |event| records.lock().unwrap().push(event))
    };
    let diagnostics = crate::sync::diagnostics::RoundDiagnostics::new(sink, &fixture.token);
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets,
        session,
        &mut FolderMemory::new(),
        Some(&diagnostics),
        || async { Err(ImapError::Timeout) },
    )
    .await;
    assert!(matches!(result, Outcome::Partial(_)));
    server.await.unwrap();

    let records = records.lock().unwrap();
    let [DiagnosticEvent::SyncFolderFailure { code, command, .. }] = records.as_slice() else {
        panic!("expected one folder failure event, got {records:?}")
    };
    assert_eq!(*code, SyncFailureCode::FolderUnavailable);
    assert_eq!(command.as_deref(), Some("EXAMINE"));
    assert!(!format!("{records:?}").contains("private"));
}

#[tokio::test]
async fn non_inbox_examine_rejection_keeps_account_synced_and_cools_down_until_reconcile_or_relist()
{
    use crate::diagnostics::{DiagnosticEvent, DiagnosticSink};

    let fixture = fixture();
    let targets = replace_targets(
        &fixture,
        &[("INBOX", true), ("ContainerA", true), ("ContainerB", true)],
    );
    assert_eq!(targets[0].1, "INBOX");
    assert_eq!(targets[1].1, "ContainerA");
    assert_eq!(targets[2].1, "ContainerB");

    let mut memory = FolderMemory::new();
    let records = Arc::new(Mutex::new(Vec::new()));
    let sink: DiagnosticSink = {
        let records = records.clone();
        Arc::new(move |event| records.lock().unwrap().push(event))
    };

    // Round 1: INBOX syncs; ContainerA rejects STATUS and EXAMINE, ContainerB
    // succeeds on STATUS and rejects EXAMINE. Account stays Outcome::Synced.
    let mut round1 = authenticate_commands();
    round1.extend(folder_commands("INBOX", 21, &[2]));
    add_headers(&mut round1, &[(2, "Inbox mail")]);
    let mut container_a = folder_commands("ContainerA", 22, &[]);
    container_a.truncate(2);
    container_a[0].1 = "{tag} NO private status refusal\r\n".into();
    container_a[1].1 = "{tag} NO private examine refusal\r\n".into();
    round1.extend(container_a);
    let mut container_b = folder_commands("ContainerB", 23, &[]);
    container_b.truncate(2);
    container_b[1].1 = "{tag} BAD private examine refusal\r\n".into();
    round1.extend(container_b);
    round1.push(("LOGOUT".into(), "{tag} OK\r\n".into()));

    let (session, server) = scripted_session(round1).await;
    let diagnostics = crate::sync::diagnostics::RoundDiagnostics::new(sink.clone(), &fixture.token);
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets.clone(),
        session,
        &mut memory,
        Some(&diagnostics),
        || async { panic!("completed rejection must not reconnect") },
    )
    .await;
    assert!(matches!(result, Outcome::Synced));
    server.await.unwrap();

    {
        let states = fixture.shared.states.lock().unwrap();
        let state = &states[&fixture.account_id];
        assert_eq!(state.folders[0].phase, FolderSyncPhase::Idle);
        for index in [1, 2] {
            assert_eq!(state.folders[index].phase, FolderSyncPhase::Failed);
            assert_eq!(
                state.folders[index].failure.as_ref().unwrap().code,
                SyncFailureCode::FolderUnavailable
            );
        }
    }
    {
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 2);
        for event in records.iter() {
            let DiagnosticEvent::SyncFolderFailure { code, command, .. } = event else {
                panic!("expected SyncFolderFailure, got {event:?}")
            };
            assert_eq!(*code, SyncFailureCode::FolderUnavailable);
            assert_eq!(command.as_deref(), Some("EXAMINE"));
        }
        assert!(!format!("{records:?}").contains("private"));
    }

    // Round 2 (same LIST cycle): begin_round resets phases to Waiting, then
    // sync_targets skips both cooled-down folders without issuing any IMAP
    // commands, emitting no extra diagnostics, and without bumping revisions.
    records.lock().unwrap().clear();
    fixture.shared.begin_round_for(&fixture.token, None);
    let before = revision_total(&fixture.shared, &fixture.token);
    let mut round2 = authenticate_commands();
    let mut inbox_status = folder_commands("INBOX", 21, &[2]);
    inbox_status.truncate(1);
    round2.extend(inbox_status);
    round2.push(("LOGOUT".into(), "{tag} OK\r\n".into()));

    let (session, server) = scripted_session(round2).await;
    let diagnostics = crate::sync::diagnostics::RoundDiagnostics::new(sink.clone(), &fixture.token);
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets.clone(),
        session,
        &mut memory,
        Some(&diagnostics),
        || async { panic!("cooled-down folders must not reconnect") },
    )
    .await;
    assert!(matches!(result, Outcome::Synced));
    server.await.unwrap();

    assert_eq!(revision_total(&fixture.shared, &fixture.token), before);
    assert!(records.lock().unwrap().is_empty());
    {
        let states = fixture.shared.states.lock().unwrap();
        let state = &states[&fixture.account_id];
        assert_eq!(state.folders[0].phase, FolderSyncPhase::Idle);
        for index in [1, 2] {
            assert_eq!(state.folders[index].phase, FolderSyncPhase::Failed);
            assert_eq!(
                state.folders[index].failure.as_ref().unwrap().code,
                SyncFailureCode::FolderUnavailable
            );
        }
    }

    // Round 3 (after LIST refresh or manual reconcile clears cooldown):
    // both folders are probed again and recover once the server allows EXAMINE.
    memory.clear_rejected_examine();
    fixture.shared.begin_round_for(&fixture.token, None);
    let mut round3 = authenticate_commands();
    let mut inbox_status = folder_commands("INBOX", 21, &[2]);
    inbox_status.truncate(1);
    round3.extend(inbox_status);
    round3.extend(folder_commands("ContainerA", 22, &[]));
    round3.extend(folder_commands("ContainerB", 23, &[]));
    round3.push(("LOGOUT".into(), "{tag} OK\r\n".into()));

    let (session, server) = scripted_session(round3).await;
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets,
        session,
        &mut memory,
        None,
        || async { Err(ImapError::Timeout) },
    )
    .await;
    assert!(matches!(result, Outcome::Synced));
    server.await.unwrap();

    let states = fixture.shared.states.lock().unwrap();
    let state = &states[&fixture.account_id];
    assert!(
        state
            .folders
            .iter()
            .all(|folder| folder.phase == FolderSyncPhase::Idle && folder.failure.is_none())
    );
}

#[tokio::test]
async fn all_folders_rejected_without_inbox_still_reports_partial_failure() {
    let fixture = fixture();
    let targets = replace_targets(&fixture, &[("Archive", true), ("Notes", true)]);
    let mut script = authenticate_commands();
    for name in ["Archive", "Notes"] {
        let mut cmds = folder_commands(name, 21, &[]);
        cmds.truncate(2);
        cmds[0].1 = "{tag} NO denied\r\n".into();
        cmds[1].1 = "{tag} NO denied\r\n".into();
        script.extend(cmds);
    }
    script.push(("LOGOUT".into(), "{tag} OK\r\n".into()));

    let (session, server) = scripted_session(script).await;
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets,
        session,
        &mut FolderMemory::new(),
        None,
        || async { Err(ImapError::Timeout) },
    )
    .await;
    let Outcome::Partial(failure) = result else {
        panic!("expected Outcome::Partial when zero folders succeeded");
    };
    assert_eq!(failure.code, SyncFailureCode::FolderUnavailable);
    server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn broken_first_folder_reconnects_with_backoff_and_resumes_after_it() {
    let fixture = fixture();
    let targets = replace_targets(&fixture, &[("INBOX", true), ("Later", true)]);
    // Repeat a complete round: INBOX always breaks, but Later is never starved.
    for _ in 0..2 {
        let mut first = authenticate_commands();
        first.push((
            "STATUS \"INBOX\" ".into(),
            "* BYE private disconnect\r\n".into(),
        ));
        let (session, server) = scripted_session(first).await;
        let mut resumed = authenticate_commands();
        // The folder that lost its connection is read again on the fresh one.
        resumed.extend(folder_commands("INBOX", 21, &[]));
        resumed.extend(folder_commands("Later", 21, &[]));
        resumed.push(("LOGOUT".into(), "{tag} OK\r\n".into()));
        let mut remaining = Some(resumed);
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let recorded = attempts.clone();
        let start = Instant::now();
        let resume_server = Arc::new(Mutex::new(None));
        let result = sync_targets(
            &fixture.shared,
            &fixture.token,
            targets.clone(),
            session,
            &mut FolderMemory::new(),
            None,
            || {
                let mut attempts = recorded.lock().unwrap();
                attempts.push(Instant::now());
                let first_failure = attempts.len() == 1;
                let script = if first_failure {
                    None
                } else {
                    remaining.take()
                };
                let resume_server = resume_server.clone();
                async move {
                    if let Some(script) = script {
                        let (session, server) = scripted_session(script).await;
                        // The script must reach LOGOUT; await it once the round exits.
                        *resume_server.lock().unwrap() = Some(server);
                        Ok(session)
                    } else {
                        Err(ImapError::Net(NetError::Connect("refused".into())))
                    }
                }
            },
        )
        .await;
        // The retried folder synced on the fresh connection, so the round ends
        // without an account failure.
        assert!(matches!(result, Outcome::Synced));
        server.await.unwrap();
        let server = resume_server.lock().unwrap().take().unwrap();
        server.await.unwrap();
        let attempts = attempts.lock().unwrap();
        assert_eq!(attempts.len(), 2);
        assert!(attempts[0].duration_since(start) >= Duration::from_secs(1));
        assert!(attempts[1].duration_since(attempts[0]) >= Duration::from_secs(2));
        let states = fixture.shared.states.lock().unwrap();
        let folders = &states[&fixture.account_id].folders;
        assert_eq!(folders[0].phase, FolderSyncPhase::Idle);
        assert_eq!(folders[1].phase, FolderSyncPhase::Idle);
    }
}

#[tokio::test]
async fn a_transient_protocol_failure_is_read_again_on_a_fresh_connection() {
    use crate::diagnostics::{DiagnosticEvent, DiagnosticSink};

    let fixture = fixture();
    let targets = replace_targets(&fixture, &[("INBOX", true)]);
    let records = Arc::new(Mutex::new(Vec::new()));
    let sink: DiagnosticSink = {
        let records = records.clone();
        Arc::new(move |event| records.lock().unwrap().push(event))
    };

    // The first connection answers STATUS with something no client can use.
    let mut first = authenticate_commands();
    first.push((
        "STATUS \"INBOX\" ".into(),
        "* ??? not a response\r\n{tag} OK\r\n".into(),
    ));
    let (session, server) = scripted_session(first).await;

    let mut resumed = authenticate_commands();
    resumed.extend(folder_commands("INBOX", 21, &[]));
    resumed.push(("LOGOUT".into(), "{tag} OK\r\n".into()));
    let mut remaining = Some(resumed);
    let resume_server = Arc::new(Mutex::new(None));

    let diagnostics = crate::sync::diagnostics::RoundDiagnostics::new(sink.clone(), &fixture.token);
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets,
        session,
        &mut FolderMemory::new(),
        Some(&diagnostics),
        || {
            let script = remaining.take();
            let resume_server = resume_server.clone();
            async move {
                match script {
                    Some(script) => {
                        let (session, server) = scripted_session(script).await;
                        *resume_server.lock().unwrap() = Some(server);
                        Ok(session)
                    }
                    None => Err(ImapError::Net(NetError::Connect("refused".into()))),
                }
            }
        },
    )
    .await;
    // The folder was read again on the fresh connection, so the round ends
    // without an error to report.
    assert!(matches!(result, Outcome::Synced));
    server.await.unwrap();
    let server = resume_server.lock().unwrap().take().unwrap();
    server.await.unwrap();
    {
        let states = fixture.shared.states.lock().unwrap();
        assert_eq!(
            states[&fixture.account_id].folders[0].phase,
            FolderSyncPhase::Idle
        );
    }
    let records = records.lock().unwrap();
    assert!(
        !records.iter().any(|event| matches!(
            event,
            DiagnosticEvent::SyncFailure { .. } | DiagnosticEvent::SyncFolderFailure { .. }
        )),
        "{records:?}"
    );
}

#[tokio::test]
async fn a_folder_failure_names_the_command_that_failed() {
    use crate::diagnostics::{DiagnosticEvent, DiagnosticSink};

    let fixture = fixture();
    let targets = replace_targets(&fixture, &[("INBOX", true)]);
    let records = Arc::new(Mutex::new(Vec::new()));
    let sink: DiagnosticSink = {
        let records = records.clone();
        Arc::new(move |event| records.lock().unwrap().push(event))
    };

    // Both connections answer STATUS with something no client can use, so the
    // folder really fails and the report has to name the operation.
    let mut first = authenticate_commands();
    first.push((
        "STATUS \"INBOX\" ".into(),
        "* ??? not a response\r\n{tag} OK\r\n".into(),
    ));
    let (session, server) = scripted_session(first).await;
    let mut resumed = authenticate_commands();
    resumed.push((
        "STATUS \"INBOX\" ".into(),
        "* ??? not a response\r\n{tag} OK\r\n".into(),
    ));
    let mut remaining = Some(resumed);
    let resume_server = Arc::new(Mutex::new(None));

    let diagnostics = crate::sync::diagnostics::RoundDiagnostics::new(sink.clone(), &fixture.token);
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets,
        session,
        &mut FolderMemory::new(),
        Some(&diagnostics),
        || {
            let script = remaining.take();
            let resume_server = resume_server.clone();
            async move {
                match script {
                    Some(script) => {
                        let (session, server) = scripted_session(script).await;
                        *resume_server.lock().unwrap() = Some(server);
                        Ok(session)
                    }
                    None => Err(ImapError::Net(NetError::Connect("refused".into()))),
                }
            }
        },
    )
    .await;
    assert!(matches!(result, Outcome::Partial(_)));
    server.await.unwrap();
    let server = resume_server.lock().unwrap().take().unwrap();
    server.await.unwrap();

    let records = records.lock().unwrap();
    let mut failures = records.iter().filter_map(|event| match event {
        DiagnosticEvent::SyncFolderFailure { code, command, .. } => Some((*code, command)),
        _ => None,
    });
    let (code, command) = failures.next().expect("a folder failure event");
    assert_eq!(code, SyncFailureCode::Protocol);
    assert_eq!(command.as_deref(), Some("STATUS"));
    assert!(failures.next().is_none(), "{records:?}");
}

#[tokio::test]
async fn a_folder_name_with_a_space_is_opened_instead_of_asked_for_its_status() {
    // A server that echoes the requested name back without quoting it answers
    // `* STATUS Deleted Messages (MESSAGES 0 ...)`, which no client can read
    // back. Such a folder is opened directly, so it syncs instead of failing
    // the account with a protocol error every round.
    let fixture = fixture();
    let targets = replace_targets(&fixture, &[("Deleted Messages", true)]);
    let mut script = authenticate_commands();
    script.extend(folder_commands("Deleted Messages", 21, &[]));
    script.push(("LOGOUT".into(), "{tag} OK goodbye\r\n".into()));
    let (session, server) = scripted_session(script).await;
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets,
        session,
        &mut FolderMemory::new(),
        None,
        || async { panic!("a folder that opens directly must not reconnect") },
    )
    .await;
    assert!(matches!(result, Outcome::Synced));
    server.await.unwrap();
    assert_eq!(
        fixture.shared.states.lock().unwrap()[&fixture.account_id].folders[0].phase,
        FolderSyncPhase::Idle
    );
}

#[tokio::test]
async fn no_inbox_nested_and_escaped_names_sync_independently_and_notify_per_folder() {
    let fixture = fixture();
    let targets = replace_targets(
        &fixture,
        &[
            ("&XfJT0ZAB-/East \"team\"", true),
            ("Empty", true),
            ("Parent", false),
        ],
    );
    let mut script = authenticate_commands();
    for (_, name) in &targets {
        let uids = if name == "Empty" { vec![] } else { vec![2] };
        script.extend(folder_commands(name, 21, &uids));
        if !uids.is_empty() {
            add_headers(&mut script, &[(2, "Nested")]);
        }
    }
    script.push(("LOGOUT".into(), "{tag} OK\r\n".into()));
    let (session, server) = scripted_session(script).await;
    assert!(matches!(
        sync_targets(
            &fixture.shared,
            &fixture.token,
            targets.clone(),
            session,
            &mut FolderMemory::new(),
            None,
            || async { Err(ImapError::Timeout) }
        )
        .await,
        Outcome::Synced
    ));
    server.await.unwrap();
    let events = fixture.events.lock().unwrap();
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
    assert!(
        events
            .iter()
            .any(|state| state.folders[0].phase == FolderSyncPhase::Idle
                && state.folders[1].phase == FolderSyncPhase::Waiting)
    );
    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(page.coverage.headers_complete);
}

#[tokio::test]
async fn queued_old_worker_cannot_write_after_generation_changes() {
    let fixture = fixture();
    let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let written = writes.clone();
    // Poll once to enqueue spawn_blocking while the service lock is unavailable.
    let service_guard = fixture.service.lock().unwrap();
    let mut old_write = Box::pin(with_store(&fixture.shared, &fixture.token, move |_| {
        written.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }));
    assert!(
        old_write
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
            .is_pending()
    );
    fixture
        .shared
        .states
        .lock()
        .unwrap()
        .get_mut(&fixture.account_id)
        .unwrap()
        .generation += 1;
    drop(service_guard);
    assert!(matches!(old_write.await, Err(SyncError::Stale)));
    assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 0);
    let before = fixture.events.lock().unwrap().len();
    fixture.shared.update(&fixture.token, |state| {
        state.failure = Some(failure(SyncFailureCode::Timeout, None, true))
    });
    assert_eq!(fixture.events.lock().unwrap().len(), before);
}

#[test]
fn successful_listing_rebuilds_runtime_states_without_resurrecting_removed_folders() {
    let fixture = fixture();
    let old = replace_targets(
        &fixture,
        &[
            ("INBOX", true),
            ("Removed", true),
            ("Parent", true),
            ("Parent/Child", true),
        ],
    );
    let removed_id = old
        .iter()
        .find(|(_, name)| name == "Removed")
        .unwrap()
        .0
        .clone();
    let parent_id = old
        .iter()
        .find(|(_, name)| name == "Parent")
        .unwrap()
        .0
        .clone();
    let child_id = old
        .iter()
        .find(|(_, name)| name == "Parent/Child")
        .unwrap()
        .0
        .clone();
    fixture
        .shared
        .folder_update(&fixture.token, &child_id, |folder| {
            folder.phase = FolderSyncPhase::Idle;
            folder.data_revision = 7;
        });
    let targets = replace_targets(
        &fixture,
        &[
            ("INBOX", true),
            ("Renamed", true),
            ("Parent", false),
            ("Parent/Child", true),
        ],
    );
    fixture
        .shared
        .folder_update(&fixture.token, &removed_id, |folder| {
            folder.phase = FolderSyncPhase::Idle
        });
    let states = fixture.shared.states.lock().unwrap();
    let state = &states[&fixture.account_id];
    assert_eq!(state.folder_revision, 2);
    assert!(
        !state
            .folders
            .iter()
            .any(|folder| folder.folder_id == removed_id || folder.folder_id == parent_id)
    );
    assert_eq!(
        state
            .folders
            .iter()
            .find(|folder| folder.folder_id == child_id)
            .unwrap()
            .data_revision,
        7
    );
    let renamed_id = &targets
        .iter()
        .find(|(_, name)| name == "Renamed")
        .unwrap()
        .0;
    assert_eq!(
        state
            .folders
            .iter()
            .find(|folder| &folder.folder_id == renamed_id)
            .unwrap()
            .phase,
        FolderSyncPhase::Waiting
    );
}

#[tokio::test]
async fn new_round_connection_and_credential_failures_do_not_keep_previous_idle_folders() {
    for blocked in [false, true] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut account_config = config(json!({"kind":"direct"}));
        account_config["imap"]["host"] = json!("127.0.0.1");
        account_config["imap"]["port"] = json!(port);
        let mut fixture = fixture_with_config(account_config.clone());
        let targets = replace_targets(&fixture, &[("INBOX", true), ("Later", true)]);
        let synced_at = "2026-10-19T00:00:00.000Z";
        for (folder_id, _) in &targets {
            fixture
                .shared
                .folder_update(&fixture.token, folder_id, |folder| {
                    folder.phase = FolderSyncPhase::Idle;
                    folder.last_synced_at = Some(synced_at.into());
                    folder.data_revision = 7;
                });
        }
        if blocked {
            // TLS changes retain mailbox identity but revoke credential trust.
            account_config["imap"]["tls"] = json!("startTls");
            account_config["authentication"]["password"] = json!({"action":"keep"});
            let account = fixture
                .service
                .lock()
                .unwrap()
                .update_connection(connection_update(
                    &fixture.account_id,
                    fixture.token.revision,
                    account_config.clone(),
                ))
                .unwrap();
            assert_eq!(account.mailbox_source_id, fixture.source);
            fixture.token.revision = account.revision;
        }
        fixture.events.lock().unwrap().clear();
        // The sender stays alive for the whole test: without it the worker stops.
        let (_activity, activity) = tokio::sync::watch::channel(Activity::Active);
        let (_config_rev_tx, config_rev) = tokio::sync::watch::channel(0u64);
        let worker = tokio::spawn(super::run(
            fixture.shared.clone(),
            fixture.token.clone(),
            Default::default(),
            activity,
            crate::sync::idle::IdleHealth::watch_closed(),
            config_rev,
        ));
        let failed = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let state = fixture.shared.states.lock().unwrap()[&fixture.account_id].clone();
                if state.phase == SyncPhase::Failed {
                    break state;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        worker.abort();
        let _ = worker.await;
        assert_eq!(
            failed.failure.unwrap().code,
            if blocked {
                SyncFailureCode::CredentialUntrusted
            } else {
                SyncFailureCode::Network
            }
        );
        assert_eq!(failed.folders.len(), 2);
        for folder in &failed.folders {
            assert_eq!(folder.phase, FolderSyncPhase::Waiting);
            assert_eq!(folder.last_synced_at.as_deref(), Some(synced_at));
            assert_eq!(folder.data_revision, 7);
            assert!(folder.failure.is_none());
        }
        let events = fixture.events.lock().unwrap();
        assert!(events.iter().any(|state| {
            state.phase == SyncPhase::Syncing
                && state
                    .folders
                    .iter()
                    .all(|folder| folder.phase == FolderSyncPhase::Waiting)
        }));
        assert!(!events.iter().any(|state| {
            state
                .folders
                .iter()
                .any(|folder| folder.phase == FolderSyncPhase::Idle)
        }));
    }
}

#[tokio::test]
async fn lossy_status_name_still_syncs_headers_and_preserves_the_status_fast_path() {
    let fixture = fixture();
    let mut memory = FolderMemory::new();
    let mut first = commands(21, &[2, 3]);
    first[2].1 =
        "* STATUS \"???\" (MESSAGES 999 UNSEEN 888 UIDNEXT 999 UIDVALIDITY 999)\r\n{tag} OK\r\n"
            .into();
    first.insert(
        4,
        (
            "UID SEARCH UNSEEN".into(),
            "* SEARCH 2\r\n{tag} OK\r\n".into(),
        ),
    );
    add_headers(&mut first, &[(2, "Unread"), (3, "Other")]);
    let (result, changed) = run_with(&fixture, first.clone(), true, &mut memory).await;
    result.unwrap();
    assert!(changed);
    {
        let service = fixture.service.lock().unwrap();
        let folders = service.mail_folders(&fixture.account_id).unwrap();
        assert!(folders[0].counts_known);
        assert_eq!((folders[0].total_count, folders[0].unread_count), (2, 1));
        let page = service.list_emails(&EmailListQuery::default()).unwrap();
        assert_eq!(page.items.len(), 2);
        let folder = &service
            .sync_folders(&fixture.account_id, &fixture.source)
            .unwrap()[0]
            .0;
        let target = crate::accounts::messages::SyncTarget {
            account_id: fixture.account_id.clone(),
            mailbox_source_id: fixture.source.clone(),
            folder_id: folder.clone(),
            uid_validity: 21,
        };
        assert_eq!(service.cached_uids(&target).unwrap().len(), 2);
    }
    // The fallback already opened the folder. No second EXAMINE is needed,
    // and an unchanged round still skips the window search and flag fetches.
    first.truncate(5);
    let (result, changed) = run_with(&fixture, first, true, &mut memory).await;
    result.unwrap();
    assert!(!changed);
}

#[tokio::test]
async fn failed_status_fallback_preserves_counts_and_cached_headers() {
    let fixture = fixture();
    let mut first = commands(21, &[2, 3]);
    add_headers(&mut first, &[(2, "Old"), (3, "Kept")]);
    run(&fixture, first, true).await.unwrap();

    let mut failed = commands(21, &[]);
    failed[2].1 = "{tag} OK\r\n".into();
    failed.truncate(4);
    failed.push((
        "UID SEARCH UNSEEN".into(),
        "{tag} NO search rejected\r\n".into(),
    ));
    assert!(run(&fixture, failed, false).await.is_err());
    let service = fixture.service.lock().unwrap();
    let folders = service.mail_folders(&fixture.account_id).unwrap();
    assert_eq!(
        folders[0].total_count, 2,
        "failed fallback is not an empty folder"
    );
    assert_eq!(
        service
            .list_emails(&EmailListQuery::default())
            .unwrap()
            .items
            .len(),
        2
    );
}

#[tokio::test]
async fn an_unchanged_folder_skips_the_full_round_and_reports_no_change() {
    let fixture = fixture();
    let mut memory = FolderMemory::new();
    let mut first = commands(21, &[2, 3]);
    add_headers(&mut first, &[(2, "Old"), (3, "Kept")]);
    let (result, changed) = run_with(&fixture, first, true, &mut memory).await;
    result.unwrap();
    assert!(changed, "the first round stores messages");

    // Same STATUS: the server script ends after STATUS, so an EXAMINE, SEARCH
    // or FETCH from the client would fail the scripted server.
    let unchanged = commands(21, &[2, 3]).into_iter().take(3).collect();
    let (result, changed) = run_with(&fixture, unchanged, true, &mut memory).await;
    result.unwrap();
    assert!(!changed, "nothing changed, so readers need not refetch");
}

fn qq_sent_fixture() -> Fixture {
    let mut account = config(json!({"kind":"direct"}));
    account["imap"]["host"] = json!("imap.qq.com");
    account["emailAddress"] = json!("lin@vip.qq.com");
    fixture_with(account, FolderRole::Sent)
}

fn accepted_sent_copy(fixture: &Fixture) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let timestamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let raw = b"From: lin@vip.qq.com\r\nTo: friend@example.com\r\nSubject: Sent copy\r\nMessage-ID: <original@vip.qq.com>\r\n\r\nbody";
    let snapshot = crate::storage::bodies::BlobStore::open(fixture._directory.path())
        .unwrap()
        .put(raw)
        .unwrap();
    let db = rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO outbox(id, account_id, client_mutation_id, queue_canonical, message_id,
         snapshot_hash, snapshot_size, envelope, subject, recipients_preview, recipient_count,
         state, accepted_at, not_before, first_queued_at, created_at, updated_at, preview,
         attachment_count)
         VALUES (?1, ?2, ?3, '{}', '<original@vip.qq.com>', ?4, ?5,
         '{\"from\":\"lin@vip.qq.com\",\"recipients\":[\"friend@example.com\"]}',
         'Sent copy', '[\"friend@example.com\"]', 1, 'accepted', ?6, ?6, ?6, ?6, ?6, 'body', 0)",
        rusqlite::params![
            id,
            fixture.account_id,
            uuid::Uuid::new_v4().to_string(),
            snapshot.sha256,
            snapshot.size as i64,
            timestamp
        ],
    )
    .unwrap();
    id
}

fn add_qq_sent_header(script: &mut Script, include_original: bool) {
    let fields = "DATE SUBJECT FROM TO CC REPLY-TO MESSAGE-ID CONTENT-TYPE CONTENT-DISPOSITION IN-REPLY-TO REFERENCES LIST-UNSUBSCRIBE LIST-ID PRECEDENCE AUTO-SUBMITTED X-AUTO-RESPONSE-SUPPRESS X-OQ-MSGID";
    let original = if include_original {
        "X-OQ-MSGID: <original@vip.qq.com>\r\n"
    } else {
        ""
    };
    let header = format!(
        "From: lin@vip.qq.com\r\nTo: friend@example.com\r\nSubject: Sent copy\r\nMessage-ID: <rewritten@qq.com>\r\n{original}\r\n"
    );
    let date = chrono::Utc::now()
        .format("%d-%b-%Y %H:%M:%S +0000")
        .to_string();
    script.push((
        format!("UID FETCH 2 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS ({fields})])"),
        format!("* 1 FETCH (UID 2 FLAGS (\\Seen) INTERNALDATE \"{date}\" RFC822.SIZE 200 BODY[HEADER.FIELDS ({fields})] {{{}}}\r\n{header})\r\n{{tag}} OK fetched\r\n", header.len()),
    ));
}

fn sent_page(fixture: &Fixture) -> crate::mail::EmailPage {
    fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery {
            account_ids: Some(vec![fixture.account_id.clone()]),
            folder_role: Some(FolderRole::Sent),
            ..Default::default()
        })
        .unwrap()
}

#[tokio::test]
async fn cached_sent_identity_refreshes_despite_unchanged_status_then_stops() {
    let fixture = qq_sent_fixture();
    let outbox = accepted_sent_copy(&fixture);
    let mut memory = FolderMemory::new();
    let mut first = commands(21, &[2]);
    add_qq_sent_header(&mut first, false);
    run_with(&fixture, first, true, &mut memory)
        .await
        .0
        .unwrap();
    assert_eq!(sent_page(&fixture).items.len(), 2);

    // A migrated cache has the standard Message-ID and an empty policy stamp.
    // Keep the round's STATUS memory unchanged to exercise the skip guard.
    let db = rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
    db.execute("UPDATE messages SET sent_identity_policy = ''", [])
        .unwrap();
    db.execute(
        "UPDATE folder_sync_cursors SET sent_identity_policy_done = NULL",
        [],
    )
    .unwrap();
    let before: String = db
        .query_row("SELECT id FROM messages WHERE uid = 2", [], |row| {
            row.get(0)
        })
        .unwrap();
    let mut repair = commands(21, &[2]);
    add_qq_sent_header(&mut repair, true);
    repair.push((
        "UID FETCH 2 (UID FLAGS)".into(),
        "* 1 FETCH (UID 2 FLAGS (\\Seen))\r\n{tag} OK flags\r\n".into(),
    ));
    let (result, changed) = run_with(&fixture, repair, true, &mut memory).await;
    result.unwrap();
    assert!(changed, "matching removes the duplicate local row");
    let page = sent_page(&fixture);
    assert_eq!(page.items.len(), 1);
    assert_eq!(
        page.items[0].id, before,
        "repair preserves the cached server row"
    );
    assert!(!page.items[0].local_only);
    assert!(
        fixture
            .service
            .lock()
            .unwrap()
            .outbox_read(&outbox)
            .unwrap()
            .server_copy_message_id
            .is_some()
    );

    // No further EXAMINE, SEARCH, identity FETCH or flags FETCH is expected.
    let unchanged = commands(21, &[2]).into_iter().take(3).collect();
    let (result, changed) = run_with(&fixture, unchanged, true, &mut memory).await;
    result.unwrap();
    assert!(!changed);
}

#[tokio::test]
async fn new_sent_header_uses_provider_identity_without_a_second_fetch() {
    let fixture = qq_sent_fixture();
    let outbox = accepted_sent_copy(&fixture);
    let mut script = commands(21, &[2]);
    add_qq_sent_header(&mut script, true);
    run(&fixture, script, true).await.unwrap();
    let page = sent_page(&fixture);
    assert_eq!(page.items.len(), 1);
    assert!(!page.items[0].local_only);
    assert!(
        fixture
            .service
            .lock()
            .unwrap()
            .outbox_read(&outbox)
            .unwrap()
            .server_copy_message_id
            .is_some()
    );
}

/// One full `sync_targets` round for the fixture's INBOX against `script`; the
/// cadence is told what the worker would tell it.
async fn inbox_round(
    fixture: &Fixture,
    mut script: Script,
    memory: &mut FolderMemory,
    cadence: &mut Cadence,
) {
    use super::super::manager::{record_round, revision_total};
    script.splice(0..0, authenticate_commands());
    script.push(("LOGOUT".into(), "{tag} OK goodbye\r\n".into()));
    let targets = fixture
        .service
        .lock()
        .unwrap()
        .sync_folders(&fixture.account_id, &fixture.source)
        .unwrap();
    fixture
        .shared
        .reconcile_targets(&fixture.token, &targets, false);
    let (session, server) = scripted_session(script).await;
    let before = revision_total(&fixture.shared, &fixture.token);
    let outcome = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets,
        session,
        memory,
        None,
        || async { Err(ImapError::Timeout) },
    )
    .await;
    assert!(matches!(outcome, Outcome::Synced));
    server.await.unwrap();
    record_round(cadence, &fixture.shared, &fixture.token, before);
}

#[tokio::test]
async fn quiet_background_rounds_keep_configured_interval_without_exponential_backoff() {
    use crate::settings::SyncInterval;
    let fixture = fixture();
    let mut memory = FolderMemory::new();
    let mut cadence = Cadence;
    let background =
        |cadence: &Cadence| cadence.wait_for(Activity::Background, SyncInterval::Minute1, false);

    // The first round stores mail.
    let mut first: Script = commands(21, &[2, 3]).into_iter().skip(2).collect();
    add_headers(&mut first, &[(2, "Old"), (3, "Kept")]);
    inbox_round(&fixture, first, &mut memory, &mut cadence).await;
    assert_eq!(background(&cadence), Some(Duration::from_secs(60)));

    // Repeated quiet STATUS rounds keep the steady configured interval instead of
    // stretching exponentially in the background.
    for _ in 0..6 {
        let quiet: Script = commands(21, &[2, 3]).into_iter().skip(2).take(1).collect();
        inbox_round(&fixture, quiet, &mut memory, &mut cadence).await;
        assert_eq!(background(&cadence), Some(Duration::from_secs(60)));
    }

    // A new message arrives: wait stays steady at the configured interval.
    let mut arrival: Script = commands(21, &[2, 3, 4]).into_iter().skip(2).collect();
    add_headers(&mut arrival, &[(4, "New")]);
    arrival.push((
        "UID FETCH ".into(),
        "* 1 FETCH (UID 2 FLAGS ())\r\n* 2 FETCH (UID 3 FLAGS ())\r\n{tag} OK flags\r\n".into(),
    ));
    inbox_round(&fixture, arrival, &mut memory, &mut cadence).await;
    assert_eq!(background(&cadence), Some(Duration::from_secs(60)));
}

/// Keeps what would go into the diagnostic log.
#[derive(Default)]
struct Capture(Arc<Mutex<Vec<crate::diagnostics::DiagnosticEvent>>>);

impl crate::events::EventSink for Capture {
    fn emit(&self, _: &CoreEvent) {}
    fn diagnostics(&self) -> Option<crate::diagnostics::DiagnosticSink> {
        let records = self.0.clone();
        Some(Arc::new(move |event| records.lock().unwrap().push(event)))
    }
}

#[tokio::test]
async fn the_log_counts_stored_mail_and_what_kept_it_quiet() {
    use crate::diagnostics::DiagnosticEvent;

    let mut fixture = fixture();
    let capture = Arc::new(Capture::default());
    Arc::get_mut(&mut fixture.shared).unwrap().events = capture.clone();
    let logged = || {
        std::mem::take(&mut *capture.0.lock().unwrap())
            .into_iter()
            .filter(|event| matches!(event, DiagnosticEvent::NewMail { .. }))
            .map(|event| {
                let mut value = serde_json::to_value(event).unwrap();
                let fields = value.as_object_mut().unwrap();
                assert!(fields.remove("account").unwrap().is_u64());
                assert!(fields.remove("folder").unwrap().is_u64());
                value
            })
            .collect::<Vec<_>>()
    };
    let now = chrono::Utc::now();

    // A first round has nothing to compare with.
    let mut first = commands(21, &[2, 5]);
    add_headers(&mut first, &[(2, "Old"), (5, "Older")]);
    run(&fixture, first, true).await.unwrap();
    assert_eq!(
        logged(),
        [json!({
            "event": "new_mail", "backend": "imap", "inbox": true, "baseline": true,
            "stored": 2, "not_newer": 0, "already_read": 0, "too_old": 0, "other": 0,
            "withheld": 0, "muted": 0, "announced": 0,
        })]
    );

    // 4 turns up below the newest known UID; 6 is new, 7 was read on another
    // device and 8 was sent days ago.
    let mut second = commands(21, &[2, 4, 5, 6, 7, 8]);
    second.push(fetched(&[
        header_with(4, "Out of order", "", now),
        header_with(6, "Fresh", "", now),
        header_with(7, "Read on phone", "\\Seen", now),
        header_with(8, "Stale", "", now - chrono::Duration::days(3)),
    ]));
    second.push(flags_of(&[2, 5]));
    run(&fixture, second, true).await.unwrap();
    assert_eq!(
        logged(),
        [json!({
            "event": "new_mail", "backend": "imap", "inbox": true, "baseline": false,
            "stored": 4, "not_newer": 1, "already_read": 1, "too_old": 1, "other": 0,
            "withheld": 0, "muted": 0, "announced": 1,
        })]
    );

    // A round that stores nothing leaves no line.
    let mut third = commands(21, &[2, 4, 5, 6, 7, 8]);
    third.push(flags_of(&[2, 4, 5, 6, 7, 8]));
    run(&fixture, third, true).await.unwrap();
    assert!(logged().is_empty());
}

#[tokio::test]
async fn a_refresh_wakes_a_worker_waiting_out_its_backoff() {
    use crate::diagnostics::{DiagnosticEvent, ImapLoginChannel, ImapLoginReason, ImapLoginStage};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut account_config = config(json!({"kind":"direct"}));
    account_config["imap"]["host"] = json!("127.0.0.1");
    account_config["imap"]["port"] = json!(port);
    let mut fixture = fixture_with_config(account_config);
    let diagnostics = Arc::new(Capture::default());
    Arc::get_mut(&mut fixture.shared).unwrap().events = diagnostics.clone();
    let wake = std::sync::Arc::new(super::SyncWake::default());
    let (_activity, activity) = tokio::sync::watch::channel(Activity::Active);
    let (_config_rev_tx, config_rev) = tokio::sync::watch::channel(0u64);
    let worker = tokio::spawn(super::run(
        fixture.shared.clone(),
        fixture.token.clone(),
        wake.clone(),
        activity,
        crate::sync::idle::IdleHealth::watch_closed(),
        config_rev,
    ));
    let sequence =
        |fixture: &Fixture| fixture.shared.states.lock().unwrap()[&fixture.account_id].clone();
    let failed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let state = sequence(&fixture);
            if state.phase == SyncPhase::Failed {
                break state;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    // The first retry is due in at least one second; a wake must beat that.
    wake.notify();
    let woken = tokio::time::timeout(Duration::from_millis(600), async {
        loop {
            let state = sequence(&fixture);
            if state.sequence > failed.sequence {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
    worker.abort();
    let _ = worker.await;
    let records = diagnostics.0.lock().unwrap();
    let [
        DiagnosticEvent::ImapLoginFailure {
            account,
            channel: ImapLoginChannel::Sync,
            stage: ImapLoginStage::Connect,
            reason: ImapLoginReason::Network,
        },
        DiagnosticEvent::SyncFailure {
            context: first,
            code: SyncFailureCode::Network,
            ..
        },
        DiagnosticEvent::SyncRetry { context: next, .. },
        ..,
    ] = records.as_slice()
    else {
        panic!("expected a network failure followed by a retry, got {records:?}")
    };
    assert_eq!(*account, first.account);
    assert_eq!(first.account, next.account);
    assert_ne!(first.round, next.round);
    assert!(woken.is_ok(), "the worker kept waiting out its backoff");
}

#[tokio::test]
async fn provider_policy_stops_before_reconnect_or_later_folders_and_keeps_cached_headers() {
    let fixture = fixture();
    let mut existing = commands(21, &[2]);
    add_headers(&mut existing, &[(2, "Cached")]);
    run(&fixture, existing, true).await.unwrap();
    let targets = replace_targets(&fixture, &[("INBOX", true), ("Later", true)]);
    let mut script = authenticate_commands();
    script.push((
        "STATUS ".into(),
        "{tag} NO Unsafe Login. Please contact kefu@188.com for help private-marker\r\n".into(),
    ));
    let (session, peer) = scripted_session(script).await;
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets,
        session,
        &mut FolderMemory::new(),
        None,
        || async {
            panic!("policy refusal must not reconnect");
            #[allow(unreachable_code)]
            Err(ImapError::Timeout)
        },
    )
    .await;
    let Outcome::Blocked(failure) = result else {
        panic!("policy must stop automatic retries");
    };
    assert_eq!(failure.code, SyncFailureCode::ProviderPolicy);
    assert!(!failure.will_retry);
    assert_eq!(failure.detail, None);
    assert!(
        !serde_json::to_string(&failure)
            .unwrap()
            .contains("private-marker")
    );
    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert!(page.items.iter().any(|mail| mail.subject == "Cached"));
    peer.await.unwrap();
}

#[tokio::test]
async fn idle_and_manual_refresh_bypass_unchanged_status_skip_for_flag_changes() {
    let fixture = fixture();
    let targets = replace_targets(&fixture, &[("INBOX", true), ("Sent", true)]);
    let mut memory = FolderMemory::new();

    // Round 1: initial full sync caches both INBOX and Sent in FolderMemory.
    let mut initial = authenticate_commands();
    initial.extend([
        (
            "STATUS \"INBOX\"".into(),
            "* STATUS \"INBOX\" (MESSAGES 1 UNSEEN 0 UIDNEXT 10 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE \"INBOX\"".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 2\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
    ]);
    add_headers(&mut initial, &[(2, "Inbox Mail")]);
    initial.extend([
        (
            "STATUS \"Sent\"".into(),
            "* STATUS \"Sent\" (MESSAGES 1 UNSEEN 0 UIDNEXT 10 UIDVALIDITY 22)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE \"Sent\"".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 22] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 3\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
    ]);
    add_headers(&mut initial, &[(3, "Sent Mail")]);
    let (session, peer) = scripted_session(initial).await;
    assert!(matches!(
        sync_targets(
            &fixture.shared,
            &fixture.token,
            targets.clone(),
            session,
            &mut memory,
            None,
            || async { Err(ImapError::Timeout) },
        )
        .await,
        Outcome::Synced
    ));
    peer.await.unwrap();

    // Round 2 (IDLE wake): STATUS is unchanged for both folders, so only INBOX
    // reconciles its flags (picking up \Flagged) while Sent still skips.
    apply_reconcile(
        &mut memory,
        &targets,
        Reconcile {
            all: false,
            inbox: true,
        },
    );
    let mut idle_round = authenticate_commands();
    idle_round.extend([
        (
            "STATUS \"INBOX\"".into(),
            "* STATUS \"INBOX\" (MESSAGES 1 UNSEEN 0 UIDNEXT 10 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE \"INBOX\"".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 2\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH 2\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 2 (UID FLAGS)".into(),
            "* 1 FETCH (UID 2 FLAGS (\\Seen \\Flagged))\r\n{tag} OK\r\n".into(),
        ),
        (
            "STATUS \"Sent\"".into(),
            "* STATUS \"Sent\" (MESSAGES 1 UNSEEN 0 UIDNEXT 10 UIDVALIDITY 22)\r\n{tag} OK\r\n"
                .into(),
        ),
    ]);
    let (session, peer) = scripted_session(idle_round).await;
    assert!(matches!(
        sync_targets(
            &fixture.shared,
            &fixture.token,
            targets.clone(),
            session,
            &mut memory,
            None,
            || async { Err(ImapError::Timeout) },
        )
        .await,
        Outcome::Synced
    ));
    peer.await.unwrap();

    let starred = |subject: &str| {
        fixture
            .service
            .lock()
            .unwrap()
            .list_emails(&EmailListQuery::default())
            .unwrap()
            .items
            .into_iter()
            .find(|mail| mail.subject == subject)
            .unwrap()
            .is_starred
    };
    assert!(starred("Inbox Mail"));
    assert!(!starred("Sent Mail"));

    // Round 3 (manual refresh): STATUS is still unchanged, yet every folder
    // reconciles its flags (clearing INBOX star and setting Sent star).
    apply_reconcile(
        &mut memory,
        &targets,
        Reconcile {
            all: true,
            inbox: false,
        },
    );
    let mut refresh_round = authenticate_commands();
    refresh_round.extend([
        (
            "STATUS \"INBOX\"".into(),
            "* STATUS \"INBOX\" (MESSAGES 1 UNSEEN 0 UIDNEXT 10 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE \"INBOX\"".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 2\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 2 (UID FLAGS)".into(),
            "* 1 FETCH (UID 2 FLAGS (\\Seen))\r\n{tag} OK\r\n".into(),
        ),
        (
            "STATUS \"Sent\"".into(),
            "* STATUS \"Sent\" (MESSAGES 1 UNSEEN 0 UIDNEXT 10 UIDVALIDITY 22)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE \"Sent\"".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 22] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 3\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH 3\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 3 (UID FLAGS)".into(),
            "* 1 FETCH (UID 3 FLAGS (\\Seen \\Flagged))\r\n{tag} OK\r\n".into(),
        ),
    ]);
    let (session, peer) = scripted_session(refresh_round).await;
    assert!(matches!(
        sync_targets(
            &fixture.shared,
            &fixture.token,
            targets,
            session,
            &mut memory,
            None,
            || async { Err(ImapError::Timeout) },
        )
        .await,
        Outcome::Synced
    ));
    peer.await.unwrap();

    assert!(!starred("Inbox Mail"));
    assert!(starred("Sent Mail"));
}

#[tokio::test]
async fn starred_messages_outside_the_date_window_are_synced_and_unstarred_cleanly() {
    let fixture = fixture();
    let old_time = chrono::Utc::now() - chrono::Duration::days(90);
    let recent_time = chrono::Utc::now() - chrono::Duration::hours(2);

    // Round 1: UID 200 is inside the 30-day window; UID 50 is 90 days old and starred.
    let mut first = authenticate_commands();
    first.extend([
        (
            "STATUS ".into(),
            "* STATUS INBOX (MESSAGES 2 UNSEEN 0 UIDNEXT 201 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE ".into(),
            "* 2 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH 50\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 50,200 (UID FLAGS INTERNALDATE".into(),
            format!(
                "{}{}{}",
                header_with(200, "Recent", "\\Seen", recent_time),
                header_with(50, "Old Star", "\\Seen \\Flagged", old_time),
                "{tag} OK headers\r\n"
            ),
        ),
    ]);
    run(&fixture, first, true).await.unwrap();

    let starred_page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery {
            starred: Some(true),
            ..EmailListQuery::default()
        })
        .unwrap();
    assert_eq!(starred_page.items.len(), 1);
    assert_eq!(starred_page.items[0].subject, "Old Star");

    // Round 2: UID 50 is unstarred remotely (no longer returned by UID SEARCH FLAGGED),
    // yet refresh_flags still checks it and clears is_starred without deleting it.
    let mut second = authenticate_commands();
    second.extend([
        (
            "STATUS ".into(),
            "* STATUS INBOX (MESSAGES 2 UNSEEN 0 UIDNEXT 201 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE ".into(),
            "* 2 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 50,200 (UID FLAGS)".into(),
            "* 1 FETCH (UID 200 FLAGS (\\Seen))\r\n* 2 FETCH (UID 50 FLAGS (\\Seen))\r\n{tag} OK\r\n"
                .into(),
        ),
    ]);
    run(&fixture, second, true).await.unwrap();

    let all = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    let old = all
        .items
        .iter()
        .find(|mail| mail.subject == "Old Star")
        .expect("unstarred older message remains visible instead of being marked deleted");
    assert!(!old.is_starred);
}

#[tokio::test]
async fn unread_messages_outside_the_date_window_sync_without_false_new_mail_and_converge_when_read()
 {
    let fixture = fixture();
    let old_time = chrono::Utc::now() - chrono::Duration::days(90);
    let recent_time = chrono::Utc::now() - chrono::Duration::hours(2);

    // Round 1: UID 200 is inside the 30-day window and read; UID 50 is 90 days old and unread.
    let mut first = authenticate_commands();
    first.extend([
        (
            "STATUS ".into(),
            "* STATUS INBOX (MESSAGES 2 UNSEEN 1 UIDNEXT 201 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE ".into(),
            "* 2 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n* OK [UIDNEXT 201] next\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH UNSEEN".into(),
            "* SEARCH 50\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 50,200 (UID FLAGS INTERNALDATE".into(),
            format!(
                "{}{}{}",
                header_with(200, "Recent", "\\Seen", recent_time),
                header_with(50, "Old Unread", "", old_time),
                "{tag} OK headers\r\n"
            ),
        ),
    ]);
    run(&fixture, first, true).await.unwrap();
    assert!(arrivals(&fixture).is_empty());

    {
        let service = fixture.service.lock().unwrap();
        let folders = service.mail_folders(&fixture.account_id).unwrap();
        assert_eq!(folders[0].unread_count, 1);
        let unread_page = service
            .list_emails(&EmailListQuery {
                unread: Some(true),
                ..EmailListQuery::default()
            })
            .unwrap();
        assert_eq!(unread_page.items.len(), 1);
        assert_eq!(unread_page.items[0].subject, "Old Unread");
        assert!(!unread_page.items[0].is_read);
    }

    // Round 2: UID 50 is marked \Seen remotely (STATUS UNSEEN drops to 0).
    // cached_unseen_refresh still checks UID 50 and converges is_read = true without deleting it.
    let mut second = authenticate_commands();
    second.extend([
        (
            "STATUS ".into(),
            "* STATUS INBOX (MESSAGES 2 UNSEEN 0 UIDNEXT 201 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE ".into(),
            "* 2 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n* OK [UIDNEXT 201] next\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 50,200 (UID FLAGS)".into(),
            "* 1 FETCH (UID 200 FLAGS (\\Seen))\r\n* 2 FETCH (UID 50 FLAGS (\\Seen))\r\n{tag} OK\r\n"
                .into(),
        ),
    ]);
    run(&fixture, second, true).await.unwrap();
    assert!(arrivals(&fixture).is_empty());

    {
        let service = fixture.service.lock().unwrap();
        let folders = service.mail_folders(&fixture.account_id).unwrap();
        assert_eq!(folders[0].unread_count, 0);
        let unread_page = service
            .list_emails(&EmailListQuery {
                unread: Some(true),
                ..EmailListQuery::default()
            })
            .unwrap();
        assert!(unread_page.items.is_empty());
        let all = service.list_emails(&EmailListQuery::default()).unwrap();
        let old = all
            .items
            .iter()
            .find(|mail| mail.subject == "Old Unread")
            .expect("read older message remains visible instead of being marked deleted");
        assert!(old.is_read);
    }

    // Round 3: An old unread message moved into INBOX with a new UID (> highest_uid)
    // is fetched via UID SEARCH UNSEEN without triggering a false NewMail notification,
    // while already-read UID 50 no longer needs flag refreshes.
    let mut third = authenticate_commands();
    third.extend([
        (
            "STATUS ".into(),
            "* STATUS INBOX (MESSAGES 3 UNSEEN 1 UIDNEXT 206 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE ".into(),
            "* 3 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n* OK [UIDNEXT 206] next\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH UNSEEN".into(),
            "* SEARCH 205\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 205 (UID FLAGS INTERNALDATE".into(),
            format!(
                "{}{}",
                header_with(205, "Moved Old Unread", "", old_time),
                "{tag} OK headers\r\n"
            ),
        ),
        (
            "UID FETCH 200 (UID FLAGS)".into(),
            "* 1 FETCH (UID 200 FLAGS (\\Seen))\r\n{tag} OK\r\n".into(),
        ),
    ]);
    run(&fixture, third, true).await.unwrap();
    assert!(
        arrivals(&fixture).is_empty(),
        "historical unread mail must not emit NewMail notifications"
    );
}

#[tokio::test]
async fn stale_status_unseen_count_reconciles_to_zero_and_stays_zero_across_fast_path() {
    let fixture = fixture();
    let mut memory = FolderMemory::new();
    let recent_time = chrono::Utc::now() - chrono::Duration::hours(1);

    // Server reports a stale UNSEEN 1 in STATUS while UID SEARCH UNSEEN finds no unread mail.
    let mut first = authenticate_commands();
    first.extend([
        (
            "STATUS ".into(),
            "* STATUS INBOX (MESSAGES 1 UNSEEN 1 UIDNEXT 201 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE ".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n* OK [UIDNEXT 201] next\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH UNSEEN".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 200 (UID FLAGS INTERNALDATE".into(),
            format!(
                "{}{}",
                header_with(200, "Already Read", "\\Seen", recent_time),
                "{tag} OK headers\r\n"
            ),
        ),
    ]);
    let (result, changed) = run_with(&fixture, first, true, &mut memory).await;
    result.unwrap();
    assert!(changed);
    assert_eq!(
        fixture
            .service
            .lock()
            .unwrap()
            .mail_folders(&fixture.account_id)
            .unwrap()[0]
            .unread_count,
        0
    );

    // Next round sees the exact same stale STATUS: fast-path skips EXAMINE/SEARCH
    // and preserves the reconciled unread_count == 0 without bouncing back to 1.
    let mut fast_path = authenticate_commands();
    fast_path.push((
        "STATUS ".into(),
        "* STATUS INBOX (MESSAGES 1 UNSEEN 1 UIDNEXT 201 UIDVALIDITY 21)\r\n{tag} OK\r\n".into(),
    ));
    let (result, changed) = run_with(&fixture, fast_path, true, &mut memory).await;
    result.unwrap();
    assert!(!changed);
    assert_eq!(
        fixture
            .service
            .lock()
            .unwrap()
            .mail_folders(&fixture.account_id)
            .unwrap()[0]
            .unread_count,
        0
    );

    // A full round that reconciles the same stale STATUS again must write the
    // corrected count once and report no change: writing the STATUS number first
    // would report a change on every round for a server that never corrects it.
    let mut full_again = authenticate_commands();
    full_again.extend([
        (
            "STATUS ".into(),
            "* STATUS INBOX (MESSAGES 1 UNSEEN 1 UIDNEXT 201 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE ".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n* OK [UIDNEXT 201] next\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH UNSEEN".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 200 (UID FLAGS)".into(),
            "* 1 FETCH (UID 200 FLAGS (\\Seen))\r\n{tag} OK flags\r\n".into(),
        ),
    ]);
    let mut fresh = FolderMemory::new();
    let (result, changed) = run_with(&fixture, full_again, true, &mut fresh).await;
    result.unwrap();
    assert!(!changed, "a repeated stale STATUS round changed nothing");
}

#[tokio::test]
async fn non_unread_folder_roles_do_not_search_historical_unseen_mail() {
    let recent_time = chrono::Utc::now() - chrono::Duration::hours(1);
    for role in [
        FolderRole::Trash,
        FolderRole::Junk,
        FolderRole::Drafts,
        FolderRole::Sent,
    ] {
        let fixture = fixture_with(config(json!({"kind":"direct"})), role);
        let mut script = authenticate_commands();
        script.extend([
            (
                "STATUS ".into(),
                "* STATUS INBOX (MESSAGES 2 UNSEEN 1 UIDNEXT 201 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                    .into(),
            ),
            (
                "EXAMINE ".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n* OK [UIDNEXT 201] next\r\n{tag} OK\r\n"
                    .into(),
            ),
            (
                "UID SEARCH SINCE ".into(),
                "* SEARCH 200\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH FLAGGED".into(),
                "* SEARCH\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID FETCH 200 (UID FLAGS INTERNALDATE".into(),
                format!(
                    "{}{}",
                    header_with(200, "Recent", "\\Seen", recent_time),
                    "{tag} OK headers\r\n"
                ),
            ),
        ]);
        run(&fixture, script, true).await.unwrap();
        let service = fixture.service.lock().unwrap();
        let folders = service.mail_folders(&fixture.account_id).unwrap();
        assert_eq!(folders[0].unread_count, 1, "{role:?}");
    }
}

#[tokio::test]
async fn imap_backfill_fetches_older_messages_marks_history_end_and_preserves_on_shrink() {
    let fixture = fixture();
    let recent_uid = 200u32;
    let old_uid = 50u32;
    let old_date = chrono::Utc::now() - chrono::Duration::days(400);

    // Hot round syncs the 30-day window (UID 200).
    let mut hot = commands(21, &[recent_uid]);
    add_headers(&mut hot, &[(recent_uid, "Recent")]);
    run(&fixture, hot, true).await.unwrap();

    // Expand sync window to All and confirm task starts in Running without waking hot sync.
    let today = chrono::Utc::now().date_naive();
    {
        let mut service = fixture.service.lock().unwrap();
        assert!(
            service
                .schedule_account_backfill(
                    &fixture.account_id,
                    crate::settings::SyncWindow::All,
                    today
                )
                .unwrap()
        );
        let tasks = service.backfill_tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(
            tasks[0].phase,
            crate::sync::backfill::BackfillPhase::Running
        );
    }

    let targets = fixture
        .service
        .lock()
        .unwrap()
        .sync_folders(&fixture.account_id, &fixture.source)
        .unwrap();
    let folder_id = targets[0].0.clone();

    let job = fixture
        .service
        .lock()
        .unwrap()
        .next_backfill_folder(&fixture.account_id, &fixture.source)
        .unwrap()
        .expect("backfill job queued");

    let mut script: Script = vec![
        ("LOGIN ".into(), "{tag} OK authenticated\r\n".into()),
        (
            "CAPABILITY".into(),
            "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
        ),
        (
            "EXAMINE ".into(),
            "* 2 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH BEFORE ".into(),
            format!("* SEARCH {old_uid}\r\n{{tag}} OK\r\n"),
        ),
        (
            format!("UID FETCH {old_uid} "),
            header_with(old_uid, "Two Years Ago", "\\Seen", old_date) + "{tag} OK fetched\r\n",
        ),
        ("LOGOUT".into(), "{tag} OK goodbye\r\n".into()),
    ];
    let _ = &mut script;
    let (client, server) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(serve(server, script));
    let endpoint = fixture
        .service
        .lock()
        .unwrap()
        .get(&fixture.account_id)
        .unwrap()
        .connection
        .imap_smtp()
        .unwrap()
        .0
        .clone();
    let login = ImapLogin {
        host: endpoint.host,
        port: 993,
        tls: crate::accounts::types::TlsMode::Implicit,
        username: "lin".into(),
        credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    };
    let mut session = imap::test_session(Box::new(client), &login).await.unwrap();
    if let Ok(mut states) = fixture.shared.states.lock()
        && let Some(state) = states.get_mut(&fixture.account_id)
    {
        state.phase = SyncPhase::Idle;
        for f in &mut state.folders {
            f.phase = FolderSyncPhase::Idle;
        }
    }
    fixture.events.lock().unwrap().clear();
    fixture.new_mail.lock().unwrap().clear();
    let wake = SyncWake::default();
    let mut did_work = false;
    let outcome = super::super::backfill::backfill_imap_folder(
        &fixture.shared,
        &fixture.token,
        &wake,
        &mut session,
        &job,
        std::time::Instant::now(),
        &mut did_work,
    )
    .await
    .unwrap();
    assert!(matches!(
        outcome,
        super::super::backfill::FolderTurn::Completed
    ));
    session.logout().await.unwrap();
    server.await.unwrap();

    // No NewMail event and no Syncing phase emitted by backfill.
    assert!(fixture.new_mail.lock().unwrap().is_empty());
    assert!(!fixture.events.lock().unwrap().iter().any(|state| {
        state.phase == SyncPhase::Syncing
            || state
                .folders
                .iter()
                .any(|f| f.phase == FolderSyncPhase::Syncing)
    }));

    // Coverage shows complete history and both emails are visible.
    {
        let service = fixture.service.lock().unwrap();
        assert!(service.backfill_tasks().unwrap().is_empty());
        let page = service
            .list_emails(&EmailListQuery {
                folder_id: Some(folder_id.clone()),
                ..EmailListQuery::default()
            })
            .unwrap();
        assert_eq!(page.items.len(), 2);
        assert!(page.coverage.history_reached_end);
        assert_eq!(page.coverage.synced_after, None);
    }

    // Shrinking back to 30 days keeps already-synced historical mail intact.
    {
        let mut service = fixture.service.lock().unwrap();
        assert!(
            !service
                .schedule_account_backfill(
                    &fixture.account_id,
                    crate::settings::SyncWindow::Days30,
                    today
                )
                .unwrap()
        );
        let page = service
            .list_emails(&EmailListQuery {
                folder_id: Some(folder_id),
                ..EmailListQuery::default()
            })
            .unwrap();
        assert_eq!(page.items.len(), 2);
        assert!(page.items.iter().any(|m| m.subject == "Two Years Ago"));
    }
}

#[tokio::test]
async fn backfill_yields_immediately_to_pending_hot_wake() {
    let fixture = fixture();
    let hot = commands(21, &[]);
    run(&fixture, hot, true).await.unwrap();
    let today = chrono::Utc::now().date_naive();
    fixture
        .service
        .lock()
        .unwrap()
        .schedule_account_backfill(
            &fixture.account_id,
            crate::settings::SyncWindow::Days90,
            today,
        )
        .unwrap();

    let wake = SyncWake::default();
    wake.notify();
    let turn =
        super::super::backfill::run_budgeted(&fixture.shared, &fixture.token, &wake, &mut None)
            .await;
    assert_eq!(turn, super::super::backfill::BackfillTurn::Interrupted);
    let tasks = fixture.service.lock().unwrap().backfill_tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        tasks[0].phase,
        crate::sync::backfill::BackfillPhase::Running
    );
}

#[tokio::test]
async fn backfill_pause_resume_cancel_and_load_older_preserve_cached_mail() {
    let fixture = fixture();
    let mut hot = commands(21, &[10]);
    add_headers(&mut hot, &[(10, "Recent")]);
    run(&fixture, hot, true).await.unwrap();

    let folder_id = fixture
        .service
        .lock()
        .unwrap()
        .sync_folders(&fixture.account_id, &fixture.source)
        .unwrap()[0]
        .0
        .clone();

    let mut service = fixture.service.lock().unwrap();
    let (account_id, queued) = service.load_older_folder(&folder_id, 90).unwrap();
    assert_eq!(account_id, fixture.account_id);
    assert!(queued);
    assert_eq!(
        service.backfill_tasks().unwrap()[0].phase,
        crate::sync::backfill::BackfillPhase::Running
    );

    assert!(
        service
            .control_account_backfill(
                &fixture.account_id,
                crate::sync::backfill::BackfillControlAction::Pause
            )
            .unwrap()
    );
    assert_eq!(
        service.backfill_tasks().unwrap()[0].phase,
        crate::sync::backfill::BackfillPhase::Paused
    );

    assert!(
        service
            .control_account_backfill(
                &fixture.account_id,
                crate::sync::backfill::BackfillControlAction::Resume
            )
            .unwrap()
    );
    assert_eq!(
        service.backfill_tasks().unwrap()[0].phase,
        crate::sync::backfill::BackfillPhase::Running
    );

    assert!(
        service
            .control_account_backfill(
                &fixture.account_id,
                crate::sync::backfill::BackfillControlAction::Cancel
            )
            .unwrap()
    );
    assert!(service.backfill_tasks().unwrap().is_empty());
    let page = service
        .list_emails(&EmailListQuery {
            folder_id: Some(folder_id),
            ..EmailListQuery::default()
        })
        .unwrap();
    assert_eq!(page.items.len(), 1);
}

#[tokio::test]
async fn ews_backfill_paginates_cursor_before_and_completes() {
    let fixture = {
        let mut f = super::super::ews::tests::fixture_with_ews(Some(
            "https://controlled.example/EWS/Exchange.asmx",
        ));
        let target = f.target.clone();
        let initial_since = (f.now.date_naive() - chrono::Duration::days(30)).to_string();
        let cursor = f
            .service
            .ensure_generation(&target, &initial_since)
            .unwrap()
            .unwrap();
        let recent = super::super::ews::tests::item("recent-item", f.now);
        let assigned = f
            .service
            .ews_assign(&target, &[(recent.id.clone(), recent.change_key.clone())])
            .unwrap()
            .unwrap();
        let rec = super::super::ews::message_record(assigned[0].uid, &recent, f.now);
        f.service
            .store_message_batch(&target, &[rec], assigned[0].uid)
            .unwrap();
        f.service.finish_backfill(&target, false).unwrap();
        f.service
            .schedule_account_backfill(
                &target.account_id,
                crate::settings::SyncWindow::Days90,
                f.now.date_naive(),
            )
            .unwrap();
        let expected_target = (f.now.date_naive() - chrono::Duration::days(90)).to_string();
        let _ = (cursor, expected_target);
        f
    };

    let account_id = fixture.target.account_id.clone();
    let source = fixture.target.mailbox_source_id.clone();
    let folder_id = fixture.target.folder_id.clone();
    let target_date = (fixture.now.date_naive() - chrono::Duration::days(90)).to_string();
    let prev_highest = fixture
        .service
        .next_backfill_folder(&account_id, &source)
        .unwrap()
        .unwrap()
        .highest_uid;
    let account_revision = fixture.service.sync_identity(&account_id).unwrap().revision;
    let service = Arc::new(Mutex::new(fixture.service));
    let events: Events = Arc::new(|_: &CoreEvent| {});
    let shared = Arc::new(Shared {
        maintenance: None,
        readers: None,
        bodies: std::sync::Weak::new(),
        service: Arc::downgrade(&service),
        states: Mutex::new(HashMap::new()),
        global_sync_window: Mutex::new(crate::settings::SyncWindow::Days90),
        global_sync_interval: Mutex::new(crate::settings::SyncInterval::Minute1),
        focused_folders: Mutex::new(HashMap::new()),
        offline_notifier: Mutex::new(None),
        writer_wakers: Mutex::new(HashMap::new()),
        pending_single_shot_auth: Mutex::new(HashMap::new()),
        sign_ins: crate::accounts::lock_service(&service).sign_ins.clone(),
        events,
    });
    let token = WorkerToken {
        account_id: account_id.clone(),
        source: source.clone(),
        backend: crate::accounts::backend::MailBackend::Ews,
        revision: account_revision,
        generation: 1,
    };
    shared.states.lock().unwrap().insert(
        account_id.clone(),
        AccountSyncState {
            account_id: account_id.clone(),
            mailbox_source_id: Some(source.clone()),
            generation: 1,
            sequence: 0,
            folder_revision: 0,
            folders: vec![FolderSyncState {
                folder_id: folder_id.clone(),
                phase: FolderSyncPhase::Idle,
                last_synced_at: None,
                failure: None,
                failure_since: None,
                data_revision: 0,
            }],
            phase: SyncPhase::Idle,
            last_synced_at: None,
            failure: None,
            failure_since: None,
        },
    );
    let job = service
        .lock()
        .unwrap()
        .next_backfill_folder(&account_id, &source)
        .unwrap()
        .unwrap();

    async fn read_http(stream: &mut DuplexStream) -> String {
        use tokio::io::AsyncReadExt as _;
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).await.unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&buf[..n]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&bytes[..end]);
                let len = head
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + len {
                    return String::from_utf8(bytes[end + 4..end + 4 + len].to_vec()).unwrap();
                }
            }
        }
    }

    async fn write_soap(stream: &mut DuplexStream, op: &str, body: &str) {
        let envelope = format!(
            "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" xmlns:m=\"http://schemas.microsoft.com/exchange/services/2006/messages\" xmlns:t=\"http://schemas.microsoft.com/exchange/services/2006/types\"><s:Body><m:{op}Response><m:ResponseMessages><m:{op}ResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode>{body}</m:{op}ResponseMessage></m:ResponseMessages></m:{op}Response></s:Body></s:Envelope>"
        );
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/xml\r\n\r\n{envelope}",
            envelope.len()
        );
        stream.write_all(reply.as_bytes()).await.unwrap();
    }

    let (client_stream, mut server_stream) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(async move {
        // Page 1 FindItem
        let req1 = read_http(&mut server_stream).await;
        assert!(req1.contains("FindItem"));
        write_soap(
            &mut server_stream,
            "FindItem",
            "<m:RootFolder IncludesLastItemInRange=\"false\" IndexedPagingOffset=\"1\" TotalItemsInView=\"2\"><t:Items><t:Message><t:ItemId Id=\"old-2\" ChangeKey=\"k2\"/><t:Subject>Old Two</t:Subject><t:DateTimeReceived>2026-09-10T10:00:00Z</t:DateTimeReceived></t:Message></t:Items></m:RootFolder>",
        )
        .await;
        // Page 1 GetItem recipients
        let get1 = read_http(&mut server_stream).await;
        assert!(get1.contains("GetItem"));
        write_soap(
            &mut server_stream,
            "GetItem",
            "<m:Items><t:Message><t:ItemId Id=\"old-2\" ChangeKey=\"k2\"/></t:Message></m:Items>",
        )
        .await;
        // Page 2 FindItem
        let req2 = read_http(&mut server_stream).await;
        assert!(req2.contains("FindItem"));
        write_soap(
            &mut server_stream,
            "FindItem",
            "<m:RootFolder IncludesLastItemInRange=\"true\" TotalItemsInView=\"1\"><t:Items><t:Message><t:ItemId Id=\"old-1\" ChangeKey=\"k1\"/><t:Subject>Old One</t:Subject><t:DateTimeReceived>2026-08-25T10:00:00Z</t:DateTimeReceived></t:Message></t:Items></m:RootFolder>",
        )
        .await;
        // Page 2 GetItem recipients
        let get2 = read_http(&mut server_stream).await;
        assert!(get2.contains("GetItem"));
        write_soap(
            &mut server_stream,
            "GetItem",
            "<m:Items><t:Message><t:ItemId Id=\"old-1\" ChangeKey=\"k1\"/></t:Message></m:Items>",
        )
        .await;
    });

    let mut client = crate::ews::EwsClient::test_stream(Box::new(client_stream)).await;
    let wake = SyncWake::default();
    let mut did_work = false;
    let turn = super::super::backfill::backfill_ews_folder(
        &shared,
        &token,
        &wake,
        &mut client,
        &job,
        std::time::Instant::now(),
        &mut did_work,
    )
    .await
    .unwrap();
    assert!(matches!(
        turn,
        super::super::backfill::FolderTurn::Completed
    ));
    server.await.unwrap();

    let service = service.lock().unwrap();
    assert!(service.backfill_tasks().unwrap().is_empty());
    let page = service
        .list_emails(&EmailListQuery {
            folder_id: Some(folder_id),
            ..EmailListQuery::default()
        })
        .unwrap();
    assert_eq!(page.items.len(), 3);
    assert!(!page.coverage.history_reached_end);
    assert_eq!(
        page.coverage.synced_after.as_deref(),
        Some(target_date.as_str())
    );
    assert!(page.items.iter().any(|m| m.subject == "Old One"));
    assert!(page.items.iter().any(|m| m.subject == "Old Two"));
    let _ = prev_highest;
}

#[test]
fn backfill_tasks_reports_known_total_while_other_folders_are_still_queued() {
    let f = fixture();
    let account_id = f.account_id.clone();
    let source = f.source.clone();
    let mut service = f.service.lock().unwrap();
    service
        .store_folders(
            &account_id,
            &source,
            &[
                FolderRecord {
                    remote_name: "INBOX".into(),
                    parent_remote_name: None,
                    name: "INBOX".into(),
                    delimiter: Some("/".into()),
                    role: FolderRole::Inbox,
                    selectable: true,
                    attributes: vec![],
                    status: None,
                },
                FolderRecord {
                    remote_name: "Sent".into(),
                    parent_remote_name: None,
                    name: "Sent".into(),
                    delimiter: Some("/".into()),
                    role: FolderRole::Sent,
                    selectable: true,
                    attributes: vec!["\\Sent".into()],
                    status: None,
                },
            ],
        )
        .unwrap();
    let folders = service.sync_folders(&account_id, &source).unwrap();
    let inbox_id = folders
        .iter()
        .find(|(_, remote)| remote == "INBOX")
        .unwrap()
        .0
        .clone();
    let sent_id = folders
        .iter()
        .find(|(_, remote)| remote == "Sent")
        .unwrap()
        .0
        .clone();

    for folder_id in [&inbox_id, &sent_id] {
        let target = crate::storage::messages::SyncTarget {
            account_id: account_id.clone(),
            mailbox_source_id: source.clone(),
            folder_id: folder_id.clone(),
            uid_validity: 1,
        };
        service.ensure_generation(&target, "2026-10-01").unwrap();
        service.finish_backfill(&target, false).unwrap();
    }

    service
        .schedule_account_backfill(
            &account_id,
            crate::settings::SyncWindow::Days90,
            chrono::NaiveDate::from_ymd_opt(2026, 10, 31).unwrap(),
        )
        .unwrap();
    let tasks = service.backfill_tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].total, None);

    let inbox_target = crate::storage::messages::SyncTarget {
        account_id: account_id.clone(),
        mailbox_source_id: source.clone(),
        folder_id: inbox_id,
        uid_validity: 1,
    };
    service
        .update_backfill_progress(&inbox_target, 200, Some(585), None, None)
        .unwrap();

    // Even though Sent still has history_total = NULL, the account task reports
    // the known progress from INBOX rather than staying indeterminate.
    let tasks = service.backfill_tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].fetched, 200);
    assert_eq!(tasks[0].total, Some(585));
}

#[tokio::test]
async fn interrupted_descending_batches_announce_each_committed_slice_and_seal_cursor() {
    let fixture = fixture();
    let now = chrono::Utc::now();
    let highest_uid = |fixture: &Fixture| -> u32 {
        let mut service = fixture.service.lock().unwrap();
        let targets = service
            .sync_folders(&fixture.account_id, &fixture.source)
            .unwrap();
        let target = crate::storage::messages::SyncTarget {
            account_id: fixture.account_id.clone(),
            mailbox_source_id: fixture.source.clone(),
            folder_id: targets[0].0.clone(),
            uid_validity: 21,
        };
        service
            .ensure_generation(&target, "2026-01-01")
            .unwrap()
            .unwrap()
            .highest_uid
    };
    let make_headers = |uids: std::ops::RangeInclusive<u32>| -> Vec<String> {
        uids.rev()
            .map(|uid| {
                header_with(
                    uid,
                    &format!("M{uid}"),
                    "",
                    now - chrono::Duration::seconds(600 - i64::from(uid)),
                )
            })
            .collect()
    };

    // Round 1: initial sync establishes cursor highest_uid = 10 with no notifications.
    let mut first = commands(21, &[10]);
    add_headers(&mut first, &[(10, "Seed")]);
    run(&fixture, first, true).await.unwrap();
    assert!(arrivals(&fixture).is_empty());
    assert_eq!(highest_uid(&fixture), 10);

    // Round 2: 250 new unread messages arrive (11..=260). Batch 1 (260..=61)
    // commits and announces immediately; Batch 2 (60..=11) fails, keeping
    // highest_uid pinned at 10 rather than leaping across the unfetched gap.
    let round2_remote: Vec<u32> = (10..=260).collect();
    let mut second = commands(21, &round2_remote);
    second.push(fetched(&make_headers(61..=260)));
    second.push(("UID FETCH ".into(), "{tag} NO transient failure\r\n".into()));
    assert!(run(&fixture, second, false).await.is_err());

    let found = arrivals(&fixture);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].count, 200);
    assert_eq!(found[0].messages.first().unwrap().subject, "M260");
    assert_eq!(found[0].messages.last().unwrap().subject, "M61");
    assert_eq!(highest_uid(&fixture), 10);

    // Round 3: 11..=30 disappeared remotely while 31..=60 remain. Resuming
    // fetches and announces only 31..=60 (never re-announcing 61..=260) and
    // seals highest_uid to 260.
    let mut round3_remote = vec![10];
    round3_remote.extend(31..=260);
    let mut third = commands(21, &round3_remote);
    third.push(fetched(&make_headers(31..=60)));
    let mut round3_cached = vec![10];
    round3_cached.extend(61..=260);
    third.push(flags_of(&round3_cached));
    run(&fixture, third, true).await.unwrap();

    let found = arrivals(&fixture);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].count, 30);
    assert_eq!(found[0].messages.first().unwrap().subject, "M60");
    assert_eq!(found[0].messages.last().unwrap().subject, "M31");
    assert_eq!(highest_uid(&fixture), 260);

    // Round 4: another 240 new messages arrive (261..=500); Batch 1 (500..=301)
    // commits while Batch 2 (300..=261) fails, leaving highest_uid at 260.
    let mut round4_remote = vec![10];
    round4_remote.extend(31..=500);
    let mut fourth = commands(21, &round4_remote);
    fourth.push(fetched(&make_headers(301..=500)));
    fourth.push(("UID FETCH ".into(), "{tag} NO transient failure\r\n".into()));
    assert!(run(&fixture, fourth, false).await.is_err());

    let found = arrivals(&fixture);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].count, 200);
    assert_eq!(highest_uid(&fixture), 260);

    // Round 5: 261..=300 were expunged on another client before resume, so
    // plan.fetch is empty. The already-resolved upper batch 301..=500 must
    // still seal highest_uid to 500 without waiting for a future arrival.
    let mut round5_remote = vec![10];
    round5_remote.extend(31..=260);
    round5_remote.extend(301..=500);
    let mut fifth = commands(21, &round5_remote);
    fifth.push(flags_of(&round5_remote));
    run(&fixture, fifth, true).await.unwrap();

    assert!(arrivals(&fixture).is_empty());
    assert_eq!(highest_uid(&fixture), 500);
}

fn commands_with_exists(validity: u32, exists: u32, uids: &[u32]) -> Script {
    let search = uids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    let mut script = vec![
        ("LOGIN ".into(), "{tag} OK authenticated\r\n".into()),
        (
            "CAPABILITY".into(),
            "* CAPABILITY IMAP4rev1\r\n{tag} OK capabilities\r\n".into(),
        ),
        (
            "STATUS ".into(),
            format!(
                "* STATUS INBOX (MESSAGES {exists} UNSEEN 0 UIDNEXT 500 UIDVALIDITY {validity})\r\n{{tag}} OK status\r\n"
            ),
        ),
        (
            "EXAMINE ".into(),
            format!(
                "* {exists} EXISTS\r\n* OK [UIDVALIDITY {validity}] generation\r\n* OK [UIDNEXT 500] next\r\n{{tag}} OK [READ-ONLY] examined\r\n"
            ),
        ),
        (
            "UID SEARCH SINCE ".into(),
            format!("* SEARCH {search}\r\n{{tag}} OK searched\r\n"),
        ),
    ];
    if exists > 0 || !uids.is_empty() {
        script.push((
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK searched\r\n".into(),
        ));
    }
    script
}

async fn run_imap_backfill_once(
    fixture: &Fixture,
    script: Script,
) -> super::super::backfill::FolderTurn {
    let job = fixture
        .service
        .lock()
        .unwrap()
        .next_backfill_folder(&fixture.account_id, &fixture.source)
        .unwrap()
        .expect("backfill job queued");
    let (client, server) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(serve(server, script));
    let endpoint = fixture
        .service
        .lock()
        .unwrap()
        .get(&fixture.account_id)
        .unwrap()
        .connection
        .imap_smtp()
        .unwrap()
        .0
        .clone();
    let login = ImapLogin {
        host: endpoint.host,
        port: 993,
        tls: crate::accounts::types::TlsMode::Implicit,
        username: "lin".into(),
        credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    };
    let mut session = imap::test_session(Box::new(client), &login).await.unwrap();
    let wake = SyncWake::default();
    let mut did_work = false;
    let outcome = super::super::backfill::backfill_imap_folder(
        &fixture.shared,
        &fixture.token,
        &wake,
        &mut session,
        &job,
        std::time::Instant::now(),
        &mut did_work,
    )
    .await
    .unwrap();
    session.logout().await.unwrap();
    server.await.unwrap();
    outcome
}

#[tokio::test]
async fn imap_unhidden_server_history_reopens_settled_all_backfill_and_fetches_old_mail() {
    let fixture = fixture();
    fixture
        .shared
        .set_global_sync_window(crate::settings::SyncWindow::All);
    let mut memory = FolderMemory::new();
    let recent_uid = 200u32;
    let mid_uid = 50u32;
    let old_uid = 10u32;
    let mid_date = chrono::Utc::now() - chrono::Duration::days(45);
    let old_date = chrono::Utc::now() - chrono::Duration::days(400);

    // Round 1: provider initially restricts IMAP visibility to last 30 days
    // (EXISTS = 1, only UID 200). Hot sync creates generation and schedules All backfill.
    let mut round1 = commands_with_exists(21, 1, &[recent_uid]);
    add_headers(&mut round1, &[(recent_uid, "Recent")]);
    run_with(&fixture, round1, true, &mut memory)
        .await
        .0
        .unwrap();

    // Initial All backfill sees 0 older UIDs (hidden by server) and settles to "all".
    let empty_backfill: Script = vec![
        ("LOGIN ".into(), "{tag} OK authenticated\r\n".into()),
        (
            "CAPABILITY".into(),
            "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
        ),
        (
            "EXAMINE ".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH BEFORE ".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        ("LOGOUT".into(), "{tag} OK goodbye\r\n".into()),
    ];
    assert!(matches!(
        run_imap_backfill_once(&fixture, empty_backfill).await,
        super::super::backfill::FolderTurn::Completed
    ));
    assert!(
        fixture
            .service
            .lock()
            .unwrap()
            .backfill_tasks()
            .unwrap()
            .is_empty()
    );

    // Round 2: user unlocks "All mail" in provider webmail (same UIDVALIDITY 21,
    // EXISTS jumps from 1 -> 3 while hot SINCE window still sees only UID 200).
    let mut round2 = commands_with_exists(21, 3, &[recent_uid]);
    round2.push((
        format!("UID FETCH {recent_uid} "),
        format!("* 1 FETCH (UID {recent_uid} FLAGS (\\Seen))\r\n{{tag}} OK fetched\r\n"),
    ));
    run_with(&fixture, round2, true, &mut memory)
        .await
        .0
        .unwrap();

    // Historical deficit must automatically re-open backfill for this folder.
    let tasks = fixture.service.lock().unwrap().backfill_tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        tasks[0].phase,
        crate::sync::backfill::BackfillPhase::Running
    );

    // Backfill searches up to window_start+1d, skips cached UID 200, and fetches 50 & 10.
    let recovery_backfill: Script = vec![
        ("LOGIN ".into(), "{tag} OK authenticated\r\n".into()),
        (
            "CAPABILITY".into(),
            "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
        ),
        (
            "EXAMINE ".into(),
            "* 3 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH BEFORE ".into(),
            format!("* SEARCH {old_uid} {mid_uid} {recent_uid}\r\n{{tag}} OK\r\n"),
        ),
        (
            format!("UID FETCH {old_uid},{mid_uid} "),
            header_with(mid_uid, "45 Days Ago", "\\Seen", mid_date)
                + &header_with(old_uid, "400 Days Ago", "\\Seen", old_date)
                + "{tag} OK fetched\r\n",
        ),
        ("LOGOUT".into(), "{tag} OK goodbye\r\n".into()),
    ];
    assert!(matches!(
        run_imap_backfill_once(&fixture, recovery_backfill).await,
        super::super::backfill::FolderTurn::Completed
    ));

    let folder_id = fixture
        .service
        .lock()
        .unwrap()
        .sync_folders(&fixture.account_id, &fixture.source)
        .unwrap()[0]
        .0
        .clone();
    let service = fixture.service.lock().unwrap();
    assert!(service.backfill_tasks().unwrap().is_empty());
    let page = service
        .list_emails(&EmailListQuery {
            folder_id: Some(folder_id),
            ..EmailListQuery::default()
        })
        .unwrap();
    assert_eq!(page.items.len(), 3);
    assert!(page.coverage.history_reached_end);
    assert!(page.items.iter().any(|m| m.subject == "45 Days Ago"));
    assert!(page.items.iter().any(|m| m.subject == "400 Days Ago"));
}

#[tokio::test]
async fn imap_phantom_exists_surplus_probes_at_most_once_and_never_loops() {
    let fixture = fixture();
    fixture
        .shared
        .set_global_sync_window(crate::settings::SyncWindow::All);
    let mut memory = FolderMemory::new();
    let recent_uid = 200u32;

    // Round 1: server reports EXISTS = 5 while only UID 200 exists in search.
    let mut round1 = commands_with_exists(21, 5, &[recent_uid]);
    add_headers(&mut round1, &[(recent_uid, "Recent")]);
    run_with(&fixture, round1, true, &mut memory)
        .await
        .0
        .unwrap();

    // Initial backfill finds nothing and settles to "all".
    let empty_backfill = || -> Script {
        vec![
            ("LOGIN ".into(), "{tag} OK authenticated\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
            ),
            (
                "EXAMINE ".into(),
                "* 5 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH BEFORE ".into(),
                "* SEARCH\r\n{tag} OK\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK goodbye\r\n".into()),
        ]
    };
    assert!(matches!(
        run_imap_backfill_once(&fixture, empty_backfill()).await,
        super::super::backfill::FolderTurn::Completed
    ));

    // Round 2 (forced full round via memory.clear()): first probe at (21, 5) runs once.
    memory.clear();
    let mut round2 = commands_with_exists(21, 5, &[recent_uid]);
    round2.push((
        format!("UID FETCH {recent_uid} "),
        format!("* 1 FETCH (UID {recent_uid} FLAGS (\\Seen))\r\n{{tag}} OK fetched\r\n"),
    ));
    run_with(&fixture, round2, true, &mut memory)
        .await
        .0
        .unwrap();
    assert_eq!(
        fixture
            .service
            .lock()
            .unwrap()
            .backfill_tasks()
            .unwrap()
            .len(),
        1
    );
    assert!(matches!(
        run_imap_backfill_once(&fixture, empty_backfill()).await,
        super::super::backfill::FolderTurn::Completed
    ));

    // Round 3 (even after another memory.clear() full reconcile): same (21, deficit=4) must NOT
    // re-schedule backfill again — zero infinite loop!
    memory.clear();
    let mut round3 = commands_with_exists(21, 5, &[recent_uid]);
    round3.push((
        format!("UID FETCH {recent_uid} "),
        format!("* 1 FETCH (UID {recent_uid} FLAGS (\\Seen))\r\n{{tag}} OK fetched\r\n"),
    ));
    run_with(&fixture, round3, true, &mut memory)
        .await
        .0
        .unwrap();
    assert!(
        fixture
            .service
            .lock()
            .unwrap()
            .backfill_tasks()
            .unwrap()
            .is_empty()
    );

    // Round 4: a normal new email arrives (EXISTS 5 -> 6, local cached 1 -> 2, deficit stays 4).
    // Even though EXISTS increased, the unexplained deficit did not grow, so backfill must NOT run.
    let new_uid = 201u32;
    let mut round4 = commands_with_exists(21, 6, &[recent_uid, new_uid]);
    add_headers(&mut round4, &[(new_uid, "Fresh Incoming")]);
    round4.push((
        format!("UID FETCH {recent_uid} "),
        format!("* 1 FETCH (UID {recent_uid} FLAGS (\\Seen))\r\n{{tag}} OK fetched\r\n"),
    ));
    run_with(&fixture, round4, true, &mut memory)
        .await
        .0
        .unwrap();
    assert!(
        fixture
            .service
            .lock()
            .unwrap()
            .backfill_tasks()
            .unwrap()
            .is_empty()
    );

    // Round 5: server genuinely unhides 2 older messages (EXISTS 6 -> 8, hot SINCE still [200, 201],
    // deficit grows 4 -> 6 > 4). Backfill must reopen once for the strictly larger deficit.
    let mut round5 = commands_with_exists(21, 8, &[recent_uid, new_uid]);
    round5.push((
        "UID FETCH ".into(),
        format!(
            "* 1 FETCH (UID {recent_uid} FLAGS (\\Seen))\r\n* 2 FETCH (UID {new_uid} FLAGS (\\Seen))\r\n{{tag}} OK fetched\r\n"
        ),
    ));
    run_with(&fixture, round5, true, &mut memory)
        .await
        .0
        .unwrap();
    assert_eq!(
        fixture
            .service
            .lock()
            .unwrap()
            .backfill_tasks()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn imap_expanding_days90_to_all_fills_previously_hidden_30_to_90_day_hole() {
    let fixture = fixture();
    fixture
        .shared
        .set_global_sync_window(crate::settings::SyncWindow::Days90);
    let recent_uid = 200u32;
    let mid_uid = 80u32;
    let mid_date = chrono::Utc::now() - chrono::Duration::days(45);

    // Round 1: server hides >30d mail while account starts with Days90.
    let mut round1 = commands_with_exists(21, 1, &[recent_uid]);
    add_headers(&mut round1, &[(recent_uid, "Recent")]);
    run(&fixture, round1, true).await.unwrap();

    // Days90 backfill sees 0 mails and advances history_covered_since to 90 days ago.
    let empty_days90: Script = vec![
        ("LOGIN ".into(), "{tag} OK authenticated\r\n".into()),
        (
            "CAPABILITY".into(),
            "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
        ),
        (
            "EXAMINE ".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        ("LOGOUT".into(), "{tag} OK goodbye\r\n".into()),
    ];
    assert!(matches!(
        run_imap_backfill_once(&fixture, empty_days90).await,
        super::super::backfill::FolderTurn::Completed
    ));

    // User unlocks provider webmail and expands MailX sync window from Days90 -> All.
    let today = chrono::Utc::now().date_naive();
    let expected_before = (today - chrono::Duration::days(29))
        .format("%d-%b-%Y")
        .to_string();
    assert!(
        fixture
            .service
            .lock()
            .unwrap()
            .schedule_account_backfill(&fixture.account_id, crate::settings::SyncWindow::All, today)
            .unwrap()
    );

    // Backfill must search BEFORE <window_start + 1d> (not BEFORE <90d ago + 1d>),
    // catching the 45-day-old UID 80 that sat inside the previously hidden 30..90d range.
    let expand_backfill: Script = vec![
        ("LOGIN ".into(), "{tag} OK authenticated\r\n".into()),
        (
            "CAPABILITY".into(),
            "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
        ),
        (
            "EXAMINE ".into(),
            "* 2 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            format!("UID SEARCH BEFORE {expected_before}"),
            format!("* SEARCH {mid_uid}\r\n{{tag}} OK\r\n"),
        ),
        (
            format!("UID FETCH {mid_uid} "),
            header_with(mid_uid, "Previously Hidden 45d", "\\Seen", mid_date)
                + "{tag} OK fetched\r\n",
        ),
        ("LOGOUT".into(), "{tag} OK goodbye\r\n".into()),
    ];
    assert!(matches!(
        run_imap_backfill_once(&fixture, expand_backfill).await,
        super::super::backfill::FolderTurn::Completed
    ));

    let folder_id = fixture
        .service
        .lock()
        .unwrap()
        .sync_folders(&fixture.account_id, &fixture.source)
        .unwrap()[0]
        .0
        .clone();
    let service = fixture.service.lock().unwrap();
    let page = service
        .list_emails(&EmailListQuery {
            folder_id: Some(folder_id),
            ..EmailListQuery::default()
        })
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(
        page.items
            .iter()
            .any(|m| m.subject == "Previously Hidden 45d")
    );
}

#[tokio::test]
async fn imap_aged_days90_cursor_whose_window_start_covers_target_never_inverts_search_or_regresses_coverage()
 {
    let fixture = fixture();
    fixture
        .shared
        .set_global_sync_window(crate::settings::SyncWindow::Days90);
    let mut memory = FolderMemory::new();
    let recent_uid = 200u32;

    // Round 1 creates the generation cursor.
    let mut round1 = commands_with_exists(21, 1, &[recent_uid]);
    add_headers(&mut round1, &[(recent_uid, "Recent")]);
    run_with(&fixture, round1, true, &mut memory)
        .await
        .0
        .unwrap();

    // Age the cursor so window_start (120d ago) already covers Days90 (90d ago),
    // and history_covered_since is even earlier (180d ago).
    let today = chrono::Utc::now().date_naive();
    let aged_window_start = (today - chrono::Duration::days(120)).to_string();
    let prior_covered = (today - chrono::Duration::days(180)).to_string();
    let days90_target = (today - chrono::Duration::days(90)).to_string();
    let folder_id = fixture
        .service
        .lock()
        .unwrap()
        .sync_folders(&fixture.account_id, &fixture.source)
        .unwrap()[0]
        .0
        .clone();
    {
        let db =
            rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
        db.execute(
            "UPDATE folder_sync_cursors
             SET window_start = ?2,
                 history_covered_since = ?3,
                 history_target_date = NULL,
                 history_state = 'idle'
             WHERE folder_id = ?1",
            rusqlite::params![folder_id, aged_window_start, prior_covered],
        )
        .unwrap();
    }

    // Round 2: remote EXISTS jumps 1 -> 5, but hot sync's window_start already covers Days90.
    // Must NOT reopen backfill or wipe prior_covered.
    let mut round2 = commands_with_exists(21, 5, &[recent_uid]);
    round2.push((
        format!("UID FETCH {recent_uid} "),
        format!("* 1 FETCH (UID {recent_uid} FLAGS (\\Seen))\r\n{{tag}} OK fetched\r\n"),
    ));
    run_with(&fixture, round2, true, &mut memory)
        .await
        .0
        .unwrap();
    assert!(
        fixture
            .service
            .lock()
            .unwrap()
            .backfill_tasks()
            .unwrap()
            .is_empty()
    );
    let page = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery {
            folder_id: Some(folder_id.clone()),
            ..EmailListQuery::default()
        })
        .unwrap();
    assert_eq!(
        page.coverage.synced_after.as_deref(),
        Some(prior_covered.as_str())
    );

    // Defense-in-depth: even if a legacy running cursor has target_date > window_start,
    // backfill_imap_folder must complete without issuing an inverted UID SEARCH or regressing coverage.
    {
        let db =
            rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
        db.execute(
            "UPDATE folder_sync_cursors
             SET history_target_date = ?2, history_state = 'running'
             WHERE folder_id = ?1",
            rusqlite::params![folder_id, days90_target],
        )
        .unwrap();
    }
    let no_search_backfill: Script = vec![
        ("LOGIN ".into(), "{tag} OK authenticated\r\n".into()),
        (
            "CAPABILITY".into(),
            "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
        ),
        ("LOGOUT".into(), "{tag} OK goodbye\r\n".into()),
    ];
    assert!(matches!(
        run_imap_backfill_once(&fixture, no_search_backfill).await,
        super::super::backfill::FolderTurn::Completed
    ));
    let page_after = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery {
            folder_id: Some(folder_id),
            ..EmailListQuery::default()
        })
        .unwrap();
    assert_eq!(
        page_after.coverage.synced_after.as_deref(),
        Some(prior_covered.as_str())
    );
}

#[tokio::test]
async fn imap_unhidden_history_respects_user_cancelled_and_paused_backfill() {
    // Part A: explicit user Cancel must never be overridden by an EXISTS jump.
    {
        let fixture = fixture();
        fixture
            .shared
            .set_global_sync_window(crate::settings::SyncWindow::All);
        let mut memory = FolderMemory::new();
        let recent_uid = 200u32;

        let mut round1 = commands_with_exists(21, 1, &[recent_uid]);
        add_headers(&mut round1, &[(recent_uid, "Recent")]);
        run_with(&fixture, round1, true, &mut memory)
            .await
            .0
            .unwrap();
        assert_eq!(
            fixture
                .service
                .lock()
                .unwrap()
                .backfill_tasks()
                .unwrap()
                .len(),
            1
        );
        assert!(
            fixture
                .service
                .lock()
                .unwrap()
                .control_account_backfill(
                    &fixture.account_id,
                    crate::sync::backfill::BackfillControlAction::Cancel
                )
                .unwrap()
        );
        assert!(
            fixture
                .service
                .lock()
                .unwrap()
                .backfill_tasks()
                .unwrap()
                .is_empty()
        );

        let mut round2 = commands_with_exists(21, 5, &[recent_uid]);
        round2.push((
            format!("UID FETCH {recent_uid} "),
            format!("* 1 FETCH (UID {recent_uid} FLAGS (\\Seen))\r\n{{tag}} OK fetched\r\n"),
        ));
        run_with(&fixture, round2, true, &mut memory)
            .await
            .0
            .unwrap();
        assert!(
            fixture
                .service
                .lock()
                .unwrap()
                .backfill_tasks()
                .unwrap()
                .is_empty(),
            "user-cancelled backfill must not be restarted automatically"
        );
    }

    // Part B: a user-paused sibling folder must prevent reopening a completed folder,
    // and resuming + settling must allow reopening on the next full round (Deferred outcome).
    {
        let fixture = fixture();
        fixture
            .shared
            .set_global_sync_window(crate::settings::SyncWindow::All);
        fixture
            .service
            .lock()
            .unwrap()
            .store_folders(
                &fixture.account_id,
                &fixture.source,
                &[
                    FolderRecord {
                        remote_name: "INBOX".into(),
                        parent_remote_name: None,
                        name: "INBOX".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Inbox,
                        selectable: true,
                        attributes: vec![],
                        status: Some(FolderStatus {
                            messages: 1,
                            unseen: 0,
                            uid_next: Some(500),
                            uid_validity: Some(21),
                            highest_modseq: None,
                        }),
                    },
                    FolderRecord {
                        remote_name: "Sent".into(),
                        parent_remote_name: None,
                        name: "Sent".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Sent,
                        selectable: true,
                        attributes: vec![],
                        status: Some(FolderStatus {
                            messages: 1,
                            unseen: 0,
                            uid_next: Some(500),
                            uid_validity: Some(22),
                            highest_modseq: None,
                        }),
                    },
                ],
            )
            .unwrap();

        let mut memory = FolderMemory::new();
        let recent_uid = 200u32;
        let mut round1 = commands_with_exists(21, 1, &[recent_uid]);
        add_headers(&mut round1, &[(recent_uid, "Recent")]);
        run_with(&fixture, round1, true, &mut memory)
            .await
            .0
            .unwrap();

        let targets = fixture
            .service
            .lock()
            .unwrap()
            .sync_folders(&fixture.account_id, &fixture.source)
            .unwrap();
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].1, "INBOX");
        let sent_folder_id = targets[1].0.clone();
        let today = chrono::Utc::now().date_naive();
        let window_start = (today - chrono::Duration::days(30)).to_string();
        {
            let mut service = fixture.service.lock().unwrap();
            service
                .ensure_generation(
                    &crate::storage::messages::SyncTarget {
                        account_id: fixture.account_id.clone(),
                        mailbox_source_id: fixture.source.clone(),
                        folder_id: sent_folder_id,
                        uid_validity: 22,
                    },
                    &window_start,
                )
                .unwrap();
            service
                .schedule_account_backfill(
                    &fixture.account_id,
                    crate::settings::SyncWindow::All,
                    today,
                )
                .unwrap();
        }

        // Complete INBOX backfill while Sent remains 'running'; INBOX transitions to 'completed'.
        let empty_backfill = |validity: u32| -> Script {
            vec![
                ("LOGIN ".into(), "{tag} OK authenticated\r\n".into()),
                (
                    "CAPABILITY".into(),
                    "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
                ),
                (
                    "EXAMINE ".into(),
                    format!("* 1 EXISTS\r\n* OK [UIDVALIDITY {validity}] ok\r\n{{tag}} OK\r\n"),
                ),
                (
                    "UID SEARCH BEFORE ".into(),
                    "* SEARCH\r\n{tag} OK\r\n".into(),
                ),
                ("LOGOUT".into(), "{tag} OK goodbye\r\n".into()),
            ]
        };
        assert!(matches!(
            run_imap_backfill_once(&fixture, empty_backfill(21)).await,
            super::super::backfill::FolderTurn::Completed
        ));

        // User pauses the account backfill: Sent becomes 'paused', INBOX stays 'completed'.
        assert!(
            fixture
                .service
                .lock()
                .unwrap()
                .control_account_backfill(
                    &fixture.account_id,
                    crate::sync::backfill::BackfillControlAction::Pause
                )
                .unwrap()
        );
        let paused_tasks = fixture.service.lock().unwrap().backfill_tasks().unwrap();
        assert_eq!(paused_tasks.len(), 1);
        assert_eq!(
            paused_tasks[0].phase,
            crate::sync::backfill::BackfillPhase::Paused
        );

        // Round 2: INBOX sees an EXISTS jump (1 -> 4) while Sent is user-paused.
        // INBOX must NOT flip back to 'running' and unpause the account.
        let mut round2 = commands_with_exists(21, 4, &[recent_uid]);
        round2.push((
            format!("UID FETCH {recent_uid} "),
            format!("* 1 FETCH (UID {recent_uid} FLAGS (\\Seen))\r\n{{tag}} OK fetched\r\n"),
        ));
        run_with(&fixture, round2, true, &mut memory)
            .await
            .0
            .unwrap();
        let still_paused = fixture.service.lock().unwrap().backfill_tasks().unwrap();
        assert_eq!(still_paused.len(), 1);
        assert_eq!(
            still_paused[0].phase,
            crate::sync::backfill::BackfillPhase::Paused,
            "completed folder must not silently unpause a user-paused account backfill"
        );

        // User resumes and Sent finishes; account settles to idle.
        assert!(
            fixture
                .service
                .lock()
                .unwrap()
                .control_account_backfill(
                    &fixture.account_id,
                    crate::sync::backfill::BackfillControlAction::Resume
                )
                .unwrap()
        );
        assert!(matches!(
            run_imap_backfill_once(&fixture, empty_backfill(22)).await,
            super::super::backfill::FolderTurn::Completed
        ));
        assert!(
            fixture
                .service
                .lock()
                .unwrap()
                .backfill_tasks()
                .unwrap()
                .is_empty()
        );

        // Round 3 (after resume + settle): because Round 2 deferred rather than recording
        // the deficit watermark, INBOX can now reopen and backfill the unhidden history.
        memory.clear();
        let mut round3 = commands_with_exists(21, 4, &[recent_uid]);
        round3.push((
            format!("UID FETCH {recent_uid} "),
            format!("* 1 FETCH (UID {recent_uid} FLAGS (\\Seen))\r\n{{tag}} OK fetched\r\n"),
        ));
        run_with(&fixture, round3, true, &mut memory)
            .await
            .0
            .unwrap();
        let reopened = fixture.service.lock().unwrap().backfill_tasks().unwrap();
        assert_eq!(reopened.len(), 1);
        assert_eq!(
            reopened[0].phase,
            crate::sync::backfill::BackfillPhase::Running
        );
    }
}

#[tokio::test]
async fn flag_refresh_recovers_from_rejected_fetch_when_expunged_uid_is_confirmed_absent() {
    let fixture = fixture();
    let old_time = chrono::Utc::now() - chrono::Duration::days(90);
    let recent_time = chrono::Utc::now() - chrono::Duration::hours(2);

    // Round 1: UID 200 is inside the 30-day window; UID 50 is 90 days old and starred.
    let mut first = authenticate_commands();
    first.extend([
        (
            "STATUS ".into(),
            "* STATUS INBOX (MESSAGES 2 UNSEEN 0 UIDNEXT 201 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE ".into(),
            "* 2 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH 50\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 50,200 (UID FLAGS INTERNALDATE".into(),
            format!(
                "{}{}{}",
                header_with(200, "Recent", "\\Seen", recent_time),
                header_with(50, "Old Star", "\\Seen \\Flagged", old_time),
                "{tag} OK headers\r\n"
            ),
        ),
    ]);
    run(&fixture, first, true).await.unwrap();

    // Round 2: UID 50 has been expunged remotely, and the server (like Feishu / go-imap)
    // replies with tagged NO to `UID FETCH 50,200 (UID FLAGS)`. Reconcile via
    // `UID SEARCH UID 50,200`, mark UID 50 deleted, and refresh UID 200's flags.
    let mut second = authenticate_commands();
    second.extend([
        (
            "STATUS ".into(),
            "* STATUS INBOX (MESSAGES 1 UNSEEN 0 UIDNEXT 201 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE ".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 50,200 (UID FLAGS)".into(),
            "{tag} NO message does not exist\r\n".into(),
        ),
        (
            "UID SEARCH UID 50,200".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 200 (UID FLAGS)".into(),
            "* 1 FETCH (UID 200 FLAGS (\\Seen \\Flagged))\r\n{tag} OK\r\n".into(),
        ),
    ]);
    run(&fixture, second, true).await.unwrap();

    let all = fixture
        .service
        .lock()
        .unwrap()
        .list_emails(&EmailListQuery::default())
        .unwrap();
    assert_eq!(all.items.len(), 1);
    assert_eq!(all.items[0].subject, "Recent");
    assert!(all.items[0].is_starred);

    // Round 3: Genuine tagged NO when all requested UIDs still exist must still fail.
    let mut third = authenticate_commands();
    third.extend([
        (
            "STATUS ".into(),
            "* STATUS INBOX (MESSAGES 1 UNSEEN 0 UIDNEXT 201 UIDVALIDITY 21)\r\n{tag} OK\r\n"
                .into(),
        ),
        (
            "EXAMINE ".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH SINCE ".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID SEARCH FLAGGED".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
        (
            "UID FETCH 200 (UID FLAGS)".into(),
            "{tag} NO temporary folder restriction\r\n".into(),
        ),
        (
            "UID SEARCH UID 200".into(),
            "* SEARCH 200\r\n{tag} OK\r\n".into(),
        ),
    ]);
    let err = run(&fixture, third, true).await.unwrap_err();
    assert!(
        matches!(err, SyncError::Imap(ImapError::Rejected)),
        "{err:?}"
    );
}

#[tokio::test]
async fn mid_sync_disconnect_classifies_as_network_failure_rather_than_protocol() {
    use crate::diagnostics::{DiagnosticEvent, DiagnosticSink};

    let fixture = fixture();
    let targets = replace_targets(&fixture, &[("INBOX", true)]);
    let records = Arc::new(Mutex::new(Vec::new()));
    let sink: DiagnosticSink = {
        let records = records.clone();
        Arc::new(move |event| records.lock().unwrap().push(event))
    };

    let mut first = authenticate_commands();
    first.extend([
        (
            "STATUS \"INBOX\" ".into(),
            "* STATUS INBOX (MESSAGES 1 UNSEEN 0 UIDNEXT 10 UIDVALIDITY 21)\r\n{tag} OK\r\n".into(),
        ),
        (
            "EXAMINE ".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        ("UID SEARCH SINCE ".into(), "* BYE going away\r\n".into()),
    ]);
    let (session, server) = scripted_session(first).await;

    let mut resumed = authenticate_commands();
    resumed.extend([
        (
            "STATUS \"INBOX\" ".into(),
            "* STATUS INBOX (MESSAGES 1 UNSEEN 0 UIDNEXT 10 UIDVALIDITY 21)\r\n{tag} OK\r\n".into(),
        ),
        (
            "EXAMINE ".into(),
            "* 1 EXISTS\r\n* OK [UIDVALIDITY 21] ok\r\n{tag} OK\r\n".into(),
        ),
        ("UID SEARCH SINCE ".into(), String::new()),
    ]);
    let mut remaining = Some(resumed);
    let resume_server = Arc::new(Mutex::new(None));

    let diagnostics = crate::sync::diagnostics::RoundDiagnostics::new(sink.clone(), &fixture.token);
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets,
        session,
        &mut FolderMemory::new(),
        Some(&diagnostics),
        || {
            let script = remaining.take();
            let resume_server = resume_server.clone();
            async move {
                match script {
                    Some(script) => {
                        let (session, server) = scripted_session(script).await;
                        *resume_server.lock().unwrap() = Some(server);
                        Ok(session)
                    }
                    None => Err(ImapError::Net(NetError::Connect("refused".into()))),
                }
            }
        },
    )
    .await;
    let Outcome::Partial(failure) = result else {
        panic!("expected Outcome::Partial");
    };
    assert_eq!(failure.code, SyncFailureCode::Network);
    assert!(failure.will_retry);
    server.await.unwrap();
    let server = resume_server.lock().unwrap().take().unwrap();
    server.await.unwrap();

    let records = records.lock().unwrap();
    assert!(
        !records
            .iter()
            .any(|event| matches!(event, DiagnosticEvent::SyncFolderFailure { .. })),
        "mid-sync disconnect must not be logged as a protocol/folder failure: {records:?}"
    );
}

#[tokio::test]
async fn malformed_provider_batch_reconnects_plain_then_repairs_known_position_without_headers() {
    let fixture = fixture();
    let targets = replace_targets(&fixture, &[("INBOX", true)]);
    let script = || {
        let mut s = authenticate_commands();
        s[1].1 = s[1].1.replace("IMAP4rev1", "IMAP4rev1 OBJECTID");
        s.extend(folder_commands("INBOX", 21, &[2]));
        s
    };
    let mut first = script();
    first.push((
        "UID FETCH 2 (UID FLAGS INTERNALDATE RFC822.SIZE EMAILID".into(),
        "* ??? bad frame\r\n{tag} OK done\r\n".into(),
    ));
    let mut plain = script();
    plain.push((
        "UID FETCH 2 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK".into(),
        header(2, "plain") + "{tag} OK done\r\n",
    ));
    plain.push(("LOGOUT".into(), "{tag} OK done\r\n".into()));
    let (initial, a) = scripted_session(first).await;
    let (retry, b) = scripted_session(plain).await;
    let mut next = Some(retry);
    let mut memory = FolderMemory::new();
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets.clone(),
        initial,
        &mut memory,
        None,
        || std::future::ready(Ok(next.take().expect("only one retry"))),
    )
    .await;
    a.await.unwrap();
    b.await.unwrap();
    assert!(matches!(result, Outcome::Synced));
    let mut repair = script();
    repair.truncate(4);
    repair.push((
        "UID FETCH 2 (UID EMAILID)".into(),
        "* 1 FETCH (UID 2 EMAILID (AbC))\r\n{tag} OK done\r\n".into(),
    ));
    repair.push(("LOGOUT".into(), "{tag} OK done\r\n".into()));
    let (connection, c) = scripted_session(repair).await;
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets,
        connection,
        &mut memory,
        None,
        || async { panic!("no further reconnect") },
    )
    .await;
    c.await.unwrap();
    assert!(matches!(result, Outcome::Synced));
    let db = rusqlite::Connection::open(fixture._directory.path().join("mailx.sqlite3")).unwrap();
    let sql = "SELECT value FROM message_provider_identities p JOIN messages m ON m.id=p.message_id
               WHERE m.uid=2 AND m.subject='plain'";
    assert_eq!(
        db.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap(),
        "AbC"
    );
}
