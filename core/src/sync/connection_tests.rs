//! The sync worker against a mail server on this computer: how often it signs
//! in, and what it does when the server has had enough.

use super::*;
use crate::net::test_support::loopback_listener;
use crate::sync::backfill::BackfillPhase;
use crate::sync::diagnostics::{open_body_session, open_session};
use crate::sync::sign_in::SignInFor;
use tokio::io::{AsyncRead, AsyncWrite};

const WITH_UNSELECT: &str = "IMAP4rev1 UNSELECT";

/// Answers everything as a server with one empty inbox would.
struct MailServer {
    port: u16,
    /// Every command, after the number of its connection.
    log: Arc<Mutex<Vec<String>>>,
    /// The answer to a sign-in, when it is not accepted.
    refusal: Arc<Mutex<Option<&'static str>>>,
    /// Hang up on the first command that starts like this.
    hang_up_on: Arc<Mutex<Option<&'static str>>>,
    task: JoinHandle<()>,
}

impl Drop for MailServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl MailServer {
    async fn start(capabilities: &'static str) -> Self {
        let listener = loopback_listener().await;
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let refusal = Arc::new(Mutex::new(None));
        let hang_up_on = Arc::new(Mutex::new(None));
        let task = tokio::spawn({
            let (log, refusal, hang_up_on) = (log.clone(), refusal.clone(), hang_up_on.clone());
            async move {
                for connection in 1.. {
                    let (stream, _) = listener.accept().await.unwrap();
                    let (log, refusal, hang_up_on) =
                        (log.clone(), refusal.clone(), hang_up_on.clone());
                    tokio::spawn(async move {
                        let answer = |command: &str| {
                            let shown = if command.starts_with("LOGIN ") {
                                "LOGIN"
                            } else {
                                command
                            };
                            log.lock().unwrap().push(format!("{connection} {shown}"));
                            hang_up_on
                                .lock()
                                .unwrap()
                                .take_if(|unwanted| command.starts_with(*unwanted))
                                .is_none()
                                .then(|| match *refusal.lock().unwrap() {
                                    Some(refusal) if shown == "LOGIN" => (String::new(), refusal),
                                    _ => (reply(command, capabilities), "OK done"),
                                })
                        };
                        let _ = converse(stream, answer).await;
                    });
                }
            }
        });
        Self {
            port,
            log,
            refusal,
            hang_up_on,
            task,
        }
    }

    fn account_config(&self) -> serde_json::Value {
        let mut account = config(json!({"kind":"direct"}));
        account["imap"] =
            json!({"host":"localhost","port":self.port,"tls":"none","username":"lin"});
        account
    }

    /// An account on this server, with its inbox known already.
    fn account(&self) -> Fixture {
        fixture_with_config(self.account_config())
    }

    fn refuse(&self, answer: Option<&'static str>) {
        *self.refusal.lock().unwrap() = answer;
    }

    /// What was asked of the server, without the questions `among` leaves out.
    fn asked(&self, among: &[&str]) -> Vec<String> {
        let log = self.log.lock().unwrap();
        log.iter()
            .filter_map(|line| {
                let (connection, command) = line.split_once(' ').unwrap();
                let known = among.iter().find(|known| command.starts_with(**known))?;
                Some(format!("{connection} {known}"))
            })
            .collect()
    }

    fn count(&self, command: &str) -> usize {
        self.asked(&[command]).len()
    }

    async fn until(&self, command: &str, count: usize) {
        eventually(&format!("{command} x{count}"), || {
            self.count(command) >= count
        })
        .await;
    }
}

fn reply(command: &str, capabilities: &str) -> String {
    match command.split(' ').next().unwrap() {
        "CAPABILITY" => format!("* CAPABILITY {capabilities}\r\n"),
        "LIST" => "* LIST () \"/\" INBOX\r\n".into(),
        "STATUS" => "* STATUS INBOX (MESSAGES 0 UNSEEN 0 UIDNEXT 9 UIDVALIDITY 21)\r\n".into(),
        "EXAMINE" | "SELECT" => {
            "* 0 EXISTS\r\n* OK [UIDVALIDITY 21] v\r\n* OK [UIDNEXT 9] n\r\n".into()
        }
        "UID" if command.starts_with("UID SEARCH") => "* SEARCH\r\n".into(),
        "LOGOUT" => "* BYE bye\r\n".into(),
        _ => String::new(),
    }
}

async fn converse(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    mut answer: impl FnMut(&str) -> Option<(String, &'static str)>,
) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    stream.write_all(b"* OK ready\r\n").await?;
    let mut line = String::new();
    while stream.read_line(&mut line).await? > 0 {
        let (tag, command) = line.trim_end().split_once(' ').unwrap();
        let Some((data, end)) = answer(command) else {
            break;
        };
        stream
            .write_all(format!("{data}{tag} {end}\r\n").as_bytes())
            .await?;
        line.clear();
    }
    Ok(())
}

async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(15), async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out: {what}"));
}

/// Long enough for a connection that should not be made to show up.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

/// A running sync worker, stopped with the test.
struct Worker {
    task: JoinHandle<()>,
    wake: Arc<SyncWake>,
    activity: tokio::sync::watch::Sender<Activity>,
    _config_rev: tokio::sync::watch::Sender<u64>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Worker {
    fn start(fixture: &Fixture) -> Self {
        let wake = Arc::new(SyncWake::default());
        let (activity, activity_receiver) = tokio::sync::watch::channel(Activity::Active);
        let (config_rev, config_receiver) = tokio::sync::watch::channel(0u64);
        let task = tokio::spawn(super::super::run(
            fixture.shared.clone(),
            fixture.token.clone(),
            wake.clone(),
            activity_receiver,
            crate::sync::idle::IdleHealth::watch_closed(),
            config_receiver,
        ));
        Self {
            task,
            wake,
            activity,
            _config_rev: config_rev,
        }
    }
}

impl Fixture {
    fn state(&self) -> AccountSyncState {
        self.shared.states.lock().unwrap()[&self.account_id].clone()
    }

    async fn until_idle(&self) {
        eventually("an idle worker", || self.state().phase == SyncPhase::Idle).await;
    }

    async fn until_failed(&self) -> SyncFailure {
        eventually("a failure", || self.state().phase == SyncPhase::Failed).await;
        self.state().failure.unwrap()
    }

    fn plan(&self) -> crate::accounts::sync_plan::SyncPlan {
        let service = self.service.lock().unwrap();
        service.sync_plan(&self.account_id).ok().unwrap()
    }

    fn never_failed(&self) -> bool {
        let events = self.events.lock().unwrap();
        events.iter().all(|state| state.phase != SyncPhase::Failed)
    }
}

const ROUND: [&str; 6] = ["LOGIN", "STATUS", "EXAMINE", "UNSELECT", "NOOP", "LOGOUT"];

#[tokio::test]
async fn deep_rebuild_never_replays_deletions_after_losing_their_guard() {
    use crate::sync::writeback::{RoundEnd, WriteBackReport, run_round};

    let server = MailServer::start("IMAP4rev1 UIDPLUS").await;
    let fixture = server.account();
    let mut script = commands(21, &[2]);
    add_headers(&mut script, &[(2, "Recovered")]);
    super::run(&fixture, script, true).await.unwrap();
    let account = fixture.account_id;
    let directory = fixture._directory;
    let (id, secrets) = {
        let mut service = fixture.service.lock().unwrap();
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
            .store_folders(&account, &fixture.source, &folders)
            .unwrap();
        let page = service.list_emails(&EmailListQuery::default()).unwrap();
        let id = page.items[0].id.clone();
        let now = chrono::Utc::now();
        service
            .schedule_deletion(
                std::slice::from_ref(&id),
                false,
                now,
                chrono::Duration::zero(),
            )
            .unwrap();
        assert_eq!(
            service.claim_due_deletions(&account, now).unwrap().0.len(),
            1
        );
        (id, service.secret_store())
    };
    drop(fixture.service);

    // Losing a required table forces a clean rebuild. The surviving claim
    // would look like an ordinary deletion if copied without its guard.
    rusqlite::Connection::open(directory.path().join("mailx.sqlite3"))
        .unwrap()
        .execute_batch(
            "INSERT INTO unverified_deletions SELECT message_id FROM message_deletions;
             DROP TABLE unverified_deletions;",
        )
        .unwrap();
    let repair = crate::repair_profile_database(directory.path(), None).unwrap();
    assert!(repair.salvaged_rows > 0);
    let service = Arc::new(Mutex::new(
        AccountService::open(directory.path(), secrets).unwrap(),
    ));
    let writes = || {
        server.asked(&[
            "UID MOVE",
            "UID COPY",
            "UID STORE",
            "UID EXPUNGE",
            "EXPUNGE",
        ])
    };
    let round = run_round(&service, &account).await;
    assert_eq!(writes(), Vec::<String>::new());
    assert_eq!(round, RoundEnd::Done(WriteBackReport::default()));

    // A fresh selection of the same message can reach the very same server.
    service
        .lock()
        .unwrap()
        .schedule_deletion(&[id], false, chrono::Utc::now(), chrono::Duration::zero())
        .unwrap();
    assert_eq!(run_round(&service, &account).await.report().deleted, 1);
    assert_eq!(writes(), ["1 UID COPY", "1 UID STORE", "1 UID EXPUNGE"]);
}

#[tokio::test]
async fn rounds_share_one_sign_in_and_leave_the_mailbox_in_between() {
    let server = MailServer::start(WITH_UNSELECT).await;
    let fixture = server.account();
    let worker = Worker::start(&fixture);
    fixture.until_idle().await;
    worker.wake.notify();
    server.until("STATUS", 2).await;
    worker.wake.notify();
    server.until("STATUS", 3).await;
    // The second round found nothing new and opened no mailbox.
    assert_eq!(
        server.asked(&ROUND),
        [
            "1 LOGIN",
            "1 STATUS",
            "1 EXAMINE",
            "1 UNSELECT",
            "1 NOOP",
            "1 STATUS",
            "1 NOOP",
            "1 STATUS"
        ]
    );
}

#[tokio::test]
async fn a_server_without_unselect_is_signed_in_to_for_every_round() {
    let server = MailServer::start("IMAP4rev1").await;
    let fixture = server.account();
    let worker = Worker::start(&fixture);
    server.until("LOGOUT", 1).await;
    worker.wake.notify();
    server.until("LOGOUT", 2).await;
    assert_eq!(
        server.asked(&ROUND),
        [
            "1 LOGIN",
            "1 STATUS",
            "1 EXAMINE",
            "1 LOGOUT",
            "2 LOGIN",
            "2 STATUS",
            "2 LOGOUT"
        ]
    );
}

#[tokio::test]
async fn a_connection_lost_between_rounds_is_replaced_without_a_failure() {
    let server = MailServer::start(WITH_UNSELECT).await;
    let fixture = server.account();
    let worker = Worker::start(&fixture);
    server.until("UNSELECT", 1).await;
    *server.hang_up_on.lock().unwrap() = Some("NOOP");
    worker.wake.notify();
    server.until("STATUS", 2).await;
    fixture.until_idle().await;
    assert_eq!(server.asked(&ROUND)[4..], ["1 NOOP", "2 LOGIN", "2 STATUS"]);
    assert!(fixture.never_failed());
}

#[tokio::test]
async fn a_changed_network_starts_over_with_a_new_connection() {
    let server = MailServer::start(WITH_UNSELECT).await;
    let fixture = server.account();
    let worker = Worker::start(&fixture);
    server.until("UNSELECT", 1).await;
    worker.wake.notify_network_online();
    server.until("LOGIN", 2).await;
    assert_eq!(server.count("NOOP"), 0);
}

#[tokio::test]
async fn older_mail_is_read_on_the_connection_of_the_round() {
    for (capabilities, signed_in) in [(WITH_UNSELECT, 1), ("IMAP4rev1", 2)] {
        let server = MailServer::start(capabilities).await;
        let fixture = server.account();
        let worker = Worker::start(&fixture);
        fixture.until_idle().await;
        fixture
            .service
            .lock()
            .unwrap()
            .schedule_account_backfill(
                &fixture.account_id,
                crate::settings::SyncWindow::Days90,
                chrono::Utc::now().date_naive(),
            )
            .unwrap();
        worker.wake.notify();
        eventually("the history", || {
            let service = fixture.service.lock().unwrap();
            let tasks = service.backfill_tasks().unwrap();
            tasks
                .iter()
                .all(|task| task.phase != BackfillPhase::Running)
        })
        .await;
        let log = server.log.lock().unwrap().clone();
        assert!(
            log.iter().any(|line| {
                line.starts_with(&format!("{signed_in} UID SEARCH")) && line.contains("BEFORE")
            }),
            "{log:?}"
        );
        assert_eq!(server.count("LOGIN"), signed_in);
        assert!(fixture.never_failed());
    }
}

#[tokio::test]
async fn one_refusal_keeps_every_connection_of_the_account_away() {
    let server = MailServer::start(WITH_UNSELECT).await;
    server.refuse(Some("NO [LIMIT] come back later"));
    let fixture = server.account();
    let worker = Worker::start(&fixture);
    let failure = fixture.until_failed().await;
    assert_eq!(failure.code, SyncFailureCode::ServerBusy);
    assert!(failure.will_retry);
    assert_eq!(server.count("LOGIN"), 1);

    // Neither another connection nor anything that hurries the worker.
    let records = Capture::default();
    let sink: crate::diagnostics::DiagnosticSink = {
        let records = records.0.clone();
        Arc::new(move |event| records.lock().unwrap().push(event))
    };
    let plan = fixture.plan();
    let refused = open_session(&plan, ImapLoginChannel::Push, Some(sink)).await;
    assert_eq!(refused.err(), Some(ImapError::ServerBusy));
    assert!(records.0.lock().unwrap().is_empty(), "nothing was tried");
    worker.activity.send(Activity::Background).unwrap();
    worker.activity.send(Activity::Active).unwrap();
    worker.wake.notify_reconcile_inbox();
    worker.wake.notify_network_online();
    settle().await;
    assert_eq!(server.count("LOGIN"), 1);

    // Someone opening a message is not made to wait.
    let body = |who| open_body_session(&plan, who, ImapLoginChannel::Body, None);
    assert_eq!(
        body(SignInFor::Background).await.err(),
        Some(ImapError::ServerBusy)
    );
    assert_eq!(server.count("LOGIN"), 1);
    assert_eq!(
        body(SignInFor::User).await.err(),
        Some(ImapError::ServerBusy)
    );
    assert_eq!(server.count("LOGIN"), 2);

    // Their success tells the others that the server is willing again.
    server.refuse(None);
    assert!(body(SignInFor::User).await.is_ok());
    server.until("LOGIN", 4).await;
    fixture.until_idle().await;
    assert!(
        open_session(&plan, ImapLoginChannel::Push, None)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn notification_reads_obey_the_account_pause_but_can_use_cached_mail() {
    use crate::sync::bodies::tests::seed;

    let server = MailServer::start(WITH_UNSELECT).await;
    let other_server = MailServer::start(WITH_UNSELECT).await;
    let directory = TempDir::new().unwrap();
    let core = crate::MailxCore::open(
        directory.path(),
        Arc::new(MemorySecrets::default()),
        Handle::current(),
        Arc::new(|_: &CoreEvent| {}),
    )
    .unwrap();
    let raw = b"Subject: Your verification code\r\nContent-Type: text/plain\r\n\r\nYour verification code: 482913";
    let (plan, cached, uncached, other) = {
        let mut service = core.accounts().unwrap();
        let mut create = |name: &str, host: &MailServer| {
            let mut config = host.account_config();
            config["emailAddress"] = json!(format!("{name}@example.test"));
            config["imap"]["username"] = json!(name);
            service
                .create(
                    serde_json::from_value(json!({
                        "requestId": uuid::Uuid::new_v4().to_string(), "config": config
                    }))
                    .unwrap(),
                )
                .unwrap()
        };
        let first = create("first", &server);
        let second = create("second", &other_server);
        let size = Some(raw.len() as u32);
        let (_, ids) = seed(&mut service, &first, &[size, size]);
        let (_, other) = seed(&mut service, &second, &[size]);
        rusqlite::Connection::open(directory.path().join("mailx.sqlite3"))
            .unwrap()
            .execute(
                "UPDATE messages SET subject = 'Your verification code', received_at = ?1",
                [chrono::Utc::now().to_rfc3339()],
            )
            .unwrap();
        let identity = service.body_identity(&ids[0]).unwrap();
        let blob = service.body_blobs().put(raw).unwrap();
        let rendered = crate::mail::render::render(raw, &ids[0]).unwrap();
        assert!(service.body_begin(&identity).unwrap());
        assert!(service.body_commit(&identity, &blob, &rendered).unwrap());
        let plan = service.sync_plan(&first.id).ok().unwrap();
        (plan, ids[0].clone(), ids[1].clone(), other[0].clone())
    };

    server.refuse(Some("NO [LIMIT] come back later"));
    let refused = open_session(&plan, ImapLoginChannel::Push, None).await;
    assert_eq!(refused.err(), Some(ImapError::ServerBusy));
    server.refuse(None);
    assert!(plan.sign_in.paused());
    assert_eq!(server.count("LOGIN"), 1);
    assert_eq!(other_server.count("LOGIN"), 0);
    let (hit, miss, independent) = tokio::join!(
        core.notification_verification_code(cached),
        core.notification_verification_code(uncached.clone()),
        core.notification_verification_code(other),
    );
    assert!(hit.unwrap().is_some());
    assert!(miss.unwrap().is_none());
    assert_eq!(server.count("LOGIN"), 1);
    // The second server allows login but has an empty inbox.
    assert!(independent.unwrap().is_none());
    assert_eq!(other_server.count("LOGIN"), 1);
    assert!(plan.sign_in.paused());
    plan.sign_in.allow_now();
    assert!(
        core.notification_verification_code(uncached)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(server.count("LOGIN"), 2);
    assert_eq!(other_server.count("LOGIN"), 1);
}

#[tokio::test]
async fn a_refresh_and_new_settings_lift_the_pause() {
    let server = MailServer::start(WITH_UNSELECT).await;
    let fixture = server.account();
    let manager = SyncManager::new(
        fixture.service.clone(),
        Handle::current(),
        Arc::new(|_: &CoreEvent| {}),
    );
    let gate = fixture.plan().sign_in;
    gate.refuse();
    manager.refresh_for_agent(&fixture.account_id);
    assert!(gate.paused());
    manager.refresh(&fixture.account_id);
    assert!(!gate.paused());
    gate.refuse();
    manager.restart(&fixture.account_id);
    assert!(!gate.paused());
    server.until("LOGIN", 1).await;
}

#[tokio::test]
async fn the_sync_connection_makes_room_when_another_is_one_too_many() {
    let server = MailServer::start(WITH_UNSELECT).await;
    let fixture = server.account();
    let worker = Worker::start(&fixture);
    fixture.until_idle().await;
    settle().await;
    assert_eq!(server.count("LOGOUT"), 0);

    server.refuse(Some("NO Too many simultaneous connections"));
    let plan = fixture.plan();
    let refused = open_session(&plan, ImapLoginChannel::Push, None).await;
    assert_eq!(refused.err(), Some(ImapError::ServerBusy));
    assert!(!plan.sign_in.paused());
    server.until("LOGOUT", 1).await;

    // From now on it leaves after every round.
    server.refuse(None);
    worker.wake.notify();
    server.until("LOGOUT", 2).await;
    assert_eq!(
        server.asked(&["LOGIN", "LOGOUT"]),
        ["1 LOGIN", "2 LOGIN", "1 LOGOUT", "3 LOGIN", "3 LOGOUT"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_round_cut_off_by_a_limit_waits_for_the_shared_pause_and_then_goes_on() {
    let fixture = fixture();
    let targets = replace_targets(&fixture, &[("INBOX", true), ("Later", true)]);
    let gate = fixture.plan().sign_in;
    let mut first = authenticate_commands();
    first.push(("STATUS \"INBOX\" ".into(), "* BYE bye\r\n".into()));
    let (session, server) = scripted_session(first).await;
    let mut resumed = authenticate_commands();
    resumed.extend(folder_commands("INBOX", 21, &[]));
    resumed.extend(folder_commands("Later", 21, &[]));
    resumed.push(("LOGOUT".into(), "{tag} OK\r\n".into()));
    let mut remaining = Some(resumed);
    let attempts = Mutex::new(Vec::new());
    let result = sync_targets(
        &fixture.shared,
        &fixture.token,
        targets,
        session,
        &mut FolderMemory::new(),
        None,
        || {
            let mut attempts = attempts.lock().unwrap();
            attempts.push(Instant::now());
            let script = match attempts.len() {
                1 => {
                    gate.refuse();
                    None
                }
                _ => remaining.take(),
            };
            async move {
                match script {
                    Some(script) => Ok(scripted_session(script).await.0),
                    None => Err(ImapError::ServerBusy),
                }
            }
        },
    )
    .await;
    assert!(matches!(result, Outcome::Synced));
    server.await.unwrap();
    let attempts = attempts.into_inner().unwrap();
    assert_eq!(attempts.len(), 2);
    let waited = attempts[1] - attempts[0];
    assert!(
        (Duration::from_secs(20)..=Duration::from_secs(26)).contains(&waited),
        "{waited:?}"
    );
}

#[tokio::test]
async fn local_changes_wait_for_the_shared_pause() {
    let server = MailServer::start(WITH_UNSELECT).await;
    let fixture = server.account();
    let mut hot = commands(21, &[3]);
    add_headers(&mut hot, &[(3, "Unread")]);
    run(&fixture, hot, true).await.unwrap();
    {
        let mut service = fixture.service.lock().unwrap();
        let page = service.list_emails(&EmailListQuery::default()).unwrap();
        service
            .set_messages_flags(&[page.items[0].id.clone()], Some(true), None)
            .unwrap();
    }
    let manager = SyncManager::new(
        fixture.service.clone(),
        Handle::current(),
        Arc::new(|_: &CoreEvent| {}),
    );
    manager
        .shared
        .states
        .lock()
        .unwrap()
        .insert(fixture.account_id.clone(), fixture.state());
    let gate = fixture.plan().sign_in;
    gate.refuse();
    manager.start_writer(&fixture.account_id, fixture.token.clone(), true);
    settle().await;
    manager.changes_waiting(&fixture.account_id);
    settle().await;
    assert_eq!(server.count("LOGIN"), 0);
    gate.allow_now();
    server.until("UID STORE", 1).await;
}
