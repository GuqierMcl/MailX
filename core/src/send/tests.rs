//! The send queue against in-process fake SMTP servers. Undo windows, backoff
//! and the 24 hour limit run on a manual clock; sockets use real time.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use serde_json::json;
use tempfile::TempDir;
use tokio::runtime::Handle;
use uuid::Uuid;

use mail_parser::MimeHeaders;

use super::types::*;
use super::{Clock, SendConfig};
use crate::accounts::sync_plan::tests::{config, connection_update};
use crate::app::MailxCore;
use crate::drafts::types::Draft;
use crate::events::{CoreEvent, Events};
use crate::net::test_support::{TestTls, dead_port};
use crate::secrets::test_support::MemorySecrets;
use crate::smtp::fake_server::{self, Mode, Script, Seen, Stage};
use crate::smtp::{Timeouts, TlsSource};
use crate::{Account, ErrorCode};

const PASSWORD: &str = "mail-secret";

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, 23, 12, 0, 0).unwrap()
}

pub(super) fn id() -> String {
    Uuid::new_v4().to_string()
}

pub(super) struct Fx {
    dir: TempDir,
    pub(super) core: MailxCore,
    clock: Clock,
    events: Arc<Mutex<Vec<CoreEvent>>>,
    tls: TestTls,
    pub(super) secrets: Arc<MemorySecrets>,
}

fn open_core(
    dir: &std::path::Path,
    secrets: Arc<MemorySecrets>,
    clock: Clock,
    tls: &TestTls,
    timeouts: Timeouts,
) -> (MailxCore, Arc<Mutex<Vec<CoreEvent>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let sink: Events = Arc::new(move |event: &CoreEvent| sink.lock().unwrap().push(event.clone()));
    let core = MailxCore::open_with(
        dir,
        secrets,
        Handle::current(),
        sink,
        SendConfig {
            clock,
            timeouts,
            tls: TlsSource::Test(tls.client.clone()),
        },
    )
    .unwrap();
    (core, events)
}

pub(super) fn fixture() -> Fx {
    fixture_with(Timeouts::for_tests(Duration::from_millis(500)))
}

fn fixture_with(timeouts: Timeouts) -> Fx {
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let clock = Clock::manual(t0());
    let tls = TestTls::for_names(&["localhost"]);
    let (core, events) = open_core(dir.path(), secrets.clone(), clock.clone(), &tls, timeouts);
    Fx {
        dir,
        core,
        clock,
        events,
        tls,
        secrets,
    }
}

impl Fx {
    pub(super) async fn server(&self, change: impl FnOnce(&mut Script)) -> (u16, Seen) {
        let mut script = Script::new(Mode::Implicit(self.tls.server.clone()));
        script.password = PASSWORD;
        change(&mut script);
        fake_server::start(script).await
    }

    fn account_config(email: &str, smtp_port: u16, imap_port: u16) -> serde_json::Value {
        let mut value = config(json!({"kind":"direct"}));
        value["emailAddress"] = json!(email);
        value["imap"] =
            json!({"host":"127.0.0.1","port":imap_port,"tls":"implicit","username":"lin"});
        value["smtp"] =
            json!({"host":"localhost","port":smtp_port,"tls":"implicit","username":"lin"});
        value["authentication"]["password"] = json!({"action":"replace","value":PASSWORD});
        value
    }

    pub(super) fn account(&self, email: &str, smtp_port: u16) -> Account {
        let imap = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        self.core
            .create_account(
                serde_json::from_value(json!({
                    "requestId": id(), "config": Self::account_config(email, smtp_port, imap),
                }))
                .unwrap(),
            )
            .unwrap()
    }

    pub(super) fn draft(&self, account: &Account) -> Draft {
        self.draft_from(account, None)
    }

    fn draft_from(&self, account: &Account, from: Option<&str>) -> Draft {
        self.core
            .draft_create(
                serde_json::from_value(json!({
                    "accountId": account.id, "senderAddress": from,
                    "to": [{"name": null, "address": "li@example.org"}],
                    "cc": [], "bcc": [], "subject": "hi", "bodyHtml": "hello",
                    "clientMutationId": id(),
                }))
                .unwrap(),
                "",
            )
            .unwrap()
    }

    fn smtp_alias(&self, account: &Account, address: &str) -> String {
        self.core
            .identity_save(
                serde_json::from_value(json!({
                    "accountId":account.id,"address":address
                }))
                .unwrap(),
            )
            .unwrap()
            .into_iter()
            .find(|i| i.address == address)
            .unwrap()
            .id
            .unwrap()
    }

    fn set_alias_smtp(
        &self,
        account: &Account,
        alias: &str,
        port: u16,
        password: serde_json::Value,
    ) {
        self.core.identity_save_smtp(serde_json::from_value(json!({
            "accountId": account.id, "identityId": alias,
            "smtp":{"host":"localhost","port":port,"tls":"implicit","username":"alias-login"},
            "password": password
        })).unwrap()).unwrap();
    }

    fn set_socks_route(&self, account: &Account, proxy: u16) {
        let mut value = Self::account_config(
            &account.email_address,
            account.connection.smtp().unwrap().port,
            account.connection.imap().unwrap().port,
        );
        value["route"] = json!({"kind":"custom","proxyKind":"socks5","host":"127.0.0.1","port":proxy,"dns":"proxy","authentication":null});
        self.core
            .update_account_connection(connection_update(&account.id, account.revision, value))
            .unwrap();
    }

    fn request(draft: &Draft) -> QueueSendRequest {
        QueueSendRequest {
            draft_id: draft.id.clone(),
            expected_revision: draft.revision,
            client_mutation_id: id(),
            scheduled_at: None,
            watch_reply_until: None,
            openpgp: None,
            smime: None,
        }
    }

    fn queue(&self, draft: &Draft, undo: u32) -> OutboxItem {
        self.core
            .queue_send(Caller::Composer, Self::request(draft), undo)
            .unwrap()
    }

    async fn until(
        &self,
        item: &str,
        what: &str,
        done: impl Fn(&OutboxItem) -> bool,
    ) -> OutboxItem {
        for _ in 0..1000 {
            let current = self.core.outbox_read(item).unwrap();
            if done(&current) {
                return current;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "timed out waiting for {what}: {:?}",
            self.core.outbox_read(item)
        );
    }

    async fn reaches(&self, item: &str, state: OutboxState) -> OutboxItem {
        self.until(item, &format!("{state:?}"), |current| {
            current.state == state
        })
        .await
    }

    /// Long enough for a worker poll (10 ms) to have acted on the last change.
    async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    fn states(&self, item: &str) -> Vec<OutboxState> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                CoreEvent::Outbox(changed) if changed.outbox_id == item => Some(changed.state),
                _ => None,
            })
            .collect()
    }

    /// Waits until the announced states are `expected`, wherever `Queued` falls.
    /// The worker commits a state before it emits the event, and `queue_send`
    /// announces `Queued` only after its own commit, so a worker that is already
    /// running can announce `Sending` (or even the final state, on a slow
    /// machine) first, and a test that saw the new state in the database can be
    /// a moment ahead of the events. The UI treats events as "reload the
    /// outbox", so the order does not matter there. The worker's own states
    /// must still arrive in order, and `Queued` exactly once.
    async fn states_become(&self, id: &str, expected: &[OutboxState]) {
        let matches = |got: &[OutboxState]| {
            queued_first(got).is_some_and(|got| Some(got) == queued_first(expected))
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !matches(&self.states(id)) && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let got = self.states(id);
        assert!(matches(&got), "{got:?} is not {expected:?}");
    }
}

/// The announced states with the single `Queued` moved to the front, or `None`
/// unless `Queued` appears exactly once. See `states_become`.
fn queued_first(states: &[OutboxState]) -> Option<Vec<OutboxState>> {
    let queued = states
        .iter()
        .filter(|state| **state == OutboxState::Queued)
        .count();
    (queued == 1).then(|| {
        let mut ordered = vec![OutboxState::Queued];
        ordered.extend(
            states
                .iter()
                .copied()
                .filter(|state| *state != OutboxState::Queued),
        );
        ordered
    })
}

#[test]
fn queued_may_arrive_anywhere_but_the_worker_order_is_kept() {
    use OutboxState::{Failed, Queued, Sending};
    let expected = queued_first(&[Queued, Sending, Failed]);
    for got in [
        [Queued, Sending, Failed],
        [Sending, Queued, Failed],
        [Sending, Failed, Queued],
    ] {
        assert_eq!(queued_first(&got), expected, "{got:?}");
    }
    for got in [
        &[Sending, Failed][..],
        &[Queued, Queued, Sending, Failed],
        &[Queued, Failed, Sending],
    ] {
        assert_ne!(queued_first(got), expected, "{got:?}");
    }
}

fn connections(seen: &Seen) -> usize {
    seen.lock().unwrap().connections
}

fn data_count(seen: &Seen) -> usize {
    seen.lock()
        .unwrap()
        .log
        .iter()
        .filter(|entry| entry.as_str() == "BODY-END")
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn echoed_auth_payloads_never_enter_persisted_outbox_errors() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    for mechanism in ["LOGIN", "PLAIN", "XOAUTH2"] {
        let fx = fixture();
        let (port, _) = fx
            .server(|script| {
                script.auth = vec![mechanism];
                script.reject_with_auth_echo = true;
            })
            .await;
        let account = if mechanism == "XOAUTH2" {
            crate::accounts::oauth::tests::account_for_smtp(&fx.core, port, PASSWORD).await
        } else {
            fx.account("lin@example.com", port)
        };
        let item = fx.queue(&fx.draft(&account), 0);
        let pending = fx
            .until(&item.id, "auth refusal", |row| row.error.is_some())
            .await;
        let error = pending.error.unwrap();
        assert_eq!(error.smtp_code, Some(454), "{mechanism}: {}", error.reason);
        let stored: String = store_connection(&fx)
            .query_row(
                "SELECT last_error FROM outbox WHERE id=?1",
                [&item.id],
                |row| row.get(0),
            )
            .unwrap();
        for leaked in [
            PASSWORD.to_owned(),
            STANDARD.encode(PASSWORD),
            STANDARD.encode(format!("\0lin\0{PASSWORD}")),
            STANDARD.encode(format!("user=lin\x01auth=Bearer {PASSWORD}\x01\x01")),
        ] {
            assert!(!stored.contains(&leaked), "{mechanism}");
        }
        if mechanism != "XOAUTH2" {
            assert!(stored.contains("rejected [[redacted]]"), "{mechanism}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn queueing_is_idempotent_checks_the_revision_and_the_caller() {
    let fx = fixture();
    let (port, seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);

    let stale = QueueSendRequest {
        expected_revision: draft.revision + 1,
        ..Fx::request(&draft)
    };
    assert_eq!(
        fx.core
            .queue_send(Caller::Composer, stale, 30)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    fx.settle().await;
    assert_eq!(connections(&seen), 0);
    assert!(fx.core.list_outbox(None, true).unwrap().is_empty());

    let request = Fx::request(&draft);
    let first = fx
        .core
        .queue_send(Caller::Composer, request.clone(), 30)
        .unwrap();
    let again = fx
        .core
        .queue_send(Caller::Composer, request.clone(), 30)
        .unwrap();
    assert_eq!(first.id, again.id);
    // The main window's inline composer is the same user: a replay from it is the same item.
    let inline = fx.core.queue_send(Caller::MainWindow, request, 30).unwrap();
    assert_eq!(first.id, inline.id);
    assert_eq!(fx.core.list_outbox(None, true).unwrap().len(), 1);
    let other = fx.draft(&account);
    let reused = QueueSendRequest {
        client_mutation_id: Fx::request(&draft).client_mutation_id,
        ..Fx::request(&other)
    };
    // A fresh id for another draft is fine; the first id for another draft is not.
    fx.core.queue_send(Caller::Composer, reused, 30).unwrap();
    let clash = QueueSendRequest {
        client_mutation_id: first_mutation(&fx, &first),
        ..Fx::request(&fx.draft(&account))
    };
    assert_eq!(
        fx.core
            .queue_send(Caller::Composer, clash, 30)
            .unwrap_err()
            .code,
        ErrorCode::IdempotencyConflict
    );
}

fn first_mutation(fx: &Fx, item: &OutboxItem) -> String {
    // The mutation id is not part of the public item; read it back from the row.
    let service = fx.core.service_for_tests();
    let service = service.lock().unwrap();
    service.outbox_mutation_id(&item.id).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_sent_during_the_undo_window_and_canceling_keeps_it_unsent() {
    let fx = fixture();
    let (port, seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 30);
    assert_eq!(item.state, OutboxState::Queued);

    fx.clock.advance(Duration::from_secs(29));
    fx.settle().await;
    assert_eq!(connections(&seen), 0);
    assert_eq!(
        fx.core.outbox_read(&item.id).unwrap().state,
        OutboxState::Queued
    );

    let canceled = fx.core.outbox_cancel(&item.id).unwrap();
    assert_eq!(canceled.state, OutboxState::Canceled);
    fx.clock.advance(Duration::from_secs(3600));
    fx.settle().await;
    assert_eq!(connections(&seen), 0, "a canceled item is never sent");
    assert_eq!(
        fx.core.outbox_cancel(&item.id).unwrap_err().code,
        ErrorCode::Conflict
    );

    // The draft is editable again.
    let update = serde_json::from_value(json!({
        "id": draft.id, "expectedRevision": draft.revision, "accountId": null,
        "to": [{"name": null, "address": "li@example.org"}], "cc": [], "bcc": [],
        "subject": "edited", "bodyHtml": "x",
    }))
    .unwrap();
    assert_eq!(fx.core.draft_update(update).unwrap().subject, "edited");
    assert_eq!(
        fx.states(&item.id),
        [OutboxState::Queued, OutboxState::Canceled]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_item_is_sent_when_the_undo_window_ends_and_then_cannot_be_canceled() {
    let fx = fixture();
    let (port, seen) = fx.server(|script| script.stall = Some(Stage::Final)).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 5);
    fx.clock.advance(Duration::from_secs(5));
    let sending = fx.reaches(&item.id, OutboxState::Sending).await;
    assert_eq!(sending.attempts, 1);
    fx.until(&item.id, "body start mark", |i| i.data_started_at.is_some())
        .await;
    assert_eq!(
        fx.core.outbox_cancel(&item.id).unwrap_err().code,
        ErrorCode::AlreadySending
    );
    assert_eq!(
        fx.core.retry_outbox_now(&item.id).unwrap_err().code,
        ErrorCode::AlreadySending
    );
    assert_eq!(connections(&seen), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_advertised_size_is_kept_on_the_account_for_the_composer_hint() {
    let fx = fixture();
    // 26 MB of whole MIME is about 18 MB of attachments after the 1.37 factor.
    let size = 26 * 1024 * 1024;
    let (port, _seen) = fx.server(|s| s.size = Some(size)).await;
    let account = fx.account("lin@example.com", port);
    let before = fx.core.attachment_policy(&account.id).unwrap();
    assert_eq!(before.server_limit_mb, None);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 0);
    fx.reaches(&item.id, OutboxState::Accepted).await;
    fx.settle().await;
    let after = fx.core.attachment_policy(&account.id).unwrap();
    assert_eq!(after.server_limit_mb, Some(18));
    // Only a hint: the enforced limits are unchanged.
    assert_eq!(
        (after.max_total_bytes, after.max_count),
        (20 * 1024 * 1024, 20)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_without_size_leaves_the_policy_default() {
    let fx = fixture();
    let (port, _seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 0);
    fx.reaches(&item.id, OutboxState::Accepted).await;
    fx.settle().await;
    assert_eq!(
        fx.core
            .attachment_policy(&account.id)
            .unwrap()
            .server_limit_mb,
        None
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn acceptance_keeps_the_copy_deletes_the_draft_and_emits_events() {
    let fx = fixture();
    let (port, seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 0);
    let done = fx.reaches(&item.id, OutboxState::Accepted).await;
    assert_eq!(done.server_reply.as_ref().unwrap().code, Some(250));
    assert_eq!(
        done.accepted_at.as_deref(),
        Some("2026-10-23T12:00:00.000Z")
    );
    assert!(done.data_started_at.is_some());
    assert_eq!(done.draft_id, None);
    assert_eq!(
        fx.core.get_draft(&draft.id).unwrap_err().code,
        ErrorCode::NotFound
    );
    // The stored snapshot is what the server received.
    let stored = fx.core.outbox_mime_for_tests(&item.id);
    assert_eq!(seen.lock().unwrap().body, stored);
    assert!(String::from_utf8_lossy(&stored).contains(&done.message_id));
    // Accepted items leave the default list but stay available.
    assert!(fx.core.list_outbox(None, false).unwrap().is_empty());
    assert_eq!(fx.core.list_outbox(None, true).unwrap().len(), 1);

    fx.states_become(
        &item.id,
        &[
            OutboxState::Queued,
            OutboxState::Sending,
            OutboxState::Accepted,
        ],
    )
    .await;
    let drafts: Vec<DraftChange> = fx
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            CoreEvent::DraftChanged(changed) if changed.draft_id == draft.id => {
                Some(changed.change)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        drafts,
        [
            DraftChange::Created,
            DraftChange::Locked,
            DraftChange::Deleted
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn definite_failures_are_recorded_and_never_retried() {
    type Setup = fn(&mut Script);
    let cases: [(&str, Setup, &str, Option<u16>); 7] = [
        (
            "permanent",
            |s| {
                s.replies.insert(Stage::Mail, "550 5.7.1 denied");
            },
            "senderRejected",
            Some(550),
        ),
        (
            "recipients",
            |s| s.reject_rcpt = vec!["li@example.org"],
            "recipientsRejected",
            Some(550),
        ),
        (
            "after data",
            |s| {
                s.replies.insert(Stage::Final, "554 5.6.0 bad message");
            },
            "rejectedAfterData",
            Some(554),
        ),
        (
            "too large at mail from",
            |s| {
                s.replies.insert(Stage::Mail, "552 5.3.4 message too big");
            },
            "messageTooLarge",
            Some(552),
        ),
        (
            "too large after data",
            |s| {
                s.replies
                    .insert(Stage::Final, "552 5.2.3 message too large");
            },
            "messageTooLarge",
            Some(552),
        ),
        (
            "bare 552 after data",
            |s| {
                s.replies
                    .insert(Stage::Final, "552 requested action aborted");
            },
            "rejectedAfterData",
            Some(552),
        ),
        ("auth", |s| s.password = "other", "authRejected", Some(535)),
    ];
    for (name, setup, reason, code) in cases {
        let fx = fixture();
        let (port, seen) = fx.server(setup).await;
        let account = fx.account("lin@example.com", port);
        let draft = fx.draft(&account);
        let item = fx.queue(&draft, 0);
        let failed = fx.reaches(&item.id, OutboxState::Failed).await;
        let error = failed.error.clone().unwrap();
        assert_eq!(error.reason, reason, "{name}");
        assert_eq!(error.smtp_code, code, "{name}");
        if reason == "recipientsRejected" {
            assert_eq!(error.rejected.len(), 1);
            assert_eq!(error.rejected[0].address, "li@example.org");
            assert_eq!(data_count(&seen), 0);
        }
        assert_eq!(failed.next_attempt_at, None, "{name}");
        // The draft is back to editable and nothing is retried.
        fx.clock.advance(Duration::from_secs(48 * 3600));
        fx.settle().await;
        assert_eq!(connections(&seen), 1, "{name}");
        assert_eq!(fx.core.outbox_read(&item.id).unwrap().attempts, 1);
        assert!(fx.core.get_draft(&draft.id).is_ok(), "{name}");
        fx.states_become(
            &item.id,
            &[
                OutboxState::Queued,
                OutboxState::Sending,
                OutboxState::Failed,
            ],
        )
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_item_can_be_edited_and_sent_again_with_a_new_message_id() {
    let fx = fixture();
    let (bad, _) = fx.server(|s| s.password = "other").await;
    let (good, seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", bad);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 0);
    let failed = fx.reaches(&item.id, OutboxState::Failed).await;

    // The user fixes the connection and edits the draft.
    let mut value = Fx::account_config("lin@example.com", good, 1);
    value["imap"]["port"] = json!(account.connection.imap().unwrap().port);
    fx.core
        .update_account_connection(connection_update(&account.id, account.revision, value))
        .unwrap();
    let edited = fx
        .core
        .draft_update(
            serde_json::from_value(json!({
                "id": draft.id, "expectedRevision": draft.revision, "accountId": null,
                "to": [{"name": null, "address": "li@example.org"}], "cc": [], "bcc": [],
                "subject": "hi again", "bodyHtml": "hello",
            }))
            .unwrap(),
        )
        .unwrap();
    let second = fx.queue(&edited, 0);
    assert_ne!(second.id, item.id);
    assert_ne!(second.message_id, failed.message_id);
    fx.reaches(&second.id, OutboxState::Accepted).await;
    assert_eq!(connections(&seen), 1);
    // The earlier failure goes with the draft instead of staying in the
    // outbox with no draft to edit.
    assert_eq!(
        fx.core.outbox_read(&item.id).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(fx.core.list_outbox(None, false).unwrap().is_empty());
}

/// A failed item for a fresh draft; the server rejects the sender.
async fn failed_item(fx: &Fx) -> (Draft, OutboxItem) {
    let (port, _) = fx
        .server(|script| {
            script.replies.insert(Stage::Mail, "554 5.7.1 nope");
        })
        .await;
    let account = fx.account("lin@example.com", port);
    let draft = attached(fx, &fx.draft(&account), "a.bin", b"bytes");
    let item = fx.queue(&draft, 0);
    let failed = fx.reaches(&item.id, OutboxState::Failed).await;
    // The worker commits `Failed` before it announces it and then unlocks the
    // draft, so wait for the unlock: a test that counts events from here on
    // must not see the failure's own events.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let unlocked = || {
        fx.events.lock().unwrap().iter().any(|event| {
            matches!(
                event,
                CoreEvent::DraftChanged(changed)
                    if changed.draft_id == draft.id && changed.change == DraftChange::Unlocked
            )
        })
    };
    while !unlocked() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(unlocked(), "the failure unlocks the draft");
    (draft, failed)
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_failed_item_deletes_its_draft_and_frees_the_snapshot() {
    let fx = fixture();
    let (draft, item) = failed_item(&fx).await;
    let (hash, _) = snapshot_of(&fx, &item.id);
    let hash = hash.expect("a failed item keeps its snapshot");
    let events_before = fx.events.lock().unwrap().len();

    fx.core.outbox_delete_failed(&item.id).unwrap();

    assert_eq!(
        fx.core.outbox_read(&item.id).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        fx.core.get_draft(&draft.id).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(fx.core.list_outbox(None, true).unwrap().is_empty());
    let referenced: bool = store_connection(&fx)
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM outbox WHERE snapshot_hash = ?1)",
            [&hash],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!referenced, "nothing keeps the snapshot blob");
    // Only the draft deletion is announced; an outbox event would read as a
    // new failure.
    let after: Vec<String> = fx.events.lock().unwrap()[events_before..]
        .iter()
        .map(|event| match event {
            CoreEvent::DraftChanged(changed) => format!("draft:{:?}", changed.change),
            CoreEvent::Outbox(_) => "outbox".into(),
            _ => String::new(),
        })
        .filter(|kind| !kind.is_empty())
        .collect();
    assert_eq!(after, ["draft:Deleted"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_draft_also_removes_its_failed_items() {
    let fx = fixture();
    let (draft, item) = failed_item(&fx).await;
    fx.core.draft_delete(&draft.id).unwrap();
    assert_eq!(
        fx.core.outbox_read(&item.id).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(fx.core.list_outbox(None, false).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_item_without_a_draft_can_still_be_deleted() {
    let fx = fixture();
    let (draft, item) = failed_item(&fx).await;
    // Left behind by an earlier version: the draft is gone, the row stays.
    let db = store_connection(&fx);
    db.execute(
        "UPDATE outbox SET draft_id = NULL WHERE id = ?1",
        [&item.id],
    )
    .unwrap();
    db.execute("DELETE FROM drafts WHERE id = ?1", [&draft.id])
        .unwrap();
    drop(db);

    fx.core.outbox_delete_failed(&item.id).unwrap();
    assert!(fx.core.list_outbox(None, true).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn only_failed_items_can_be_deleted_and_a_requeued_draft_is_kept() {
    let fx = fixture();
    let (draft, failed) = failed_item(&fx).await;
    // Queued again with an undo window: the draft is locked.
    let editable = fx.core.get_draft(&draft.id).unwrap();
    let queued = fx.queue(&editable, 30);
    assert_eq!(
        fx.core.outbox_delete_failed(&queued.id).unwrap_err().code,
        ErrorCode::Conflict
    );
    assert_eq!(
        fx.core.outbox_delete_failed(&failed.id).unwrap_err().code,
        ErrorCode::DraftLocked
    );
    assert_eq!(
        fx.core.outbox_read(&failed.id).unwrap().state,
        OutboxState::Failed
    );
    assert!(fx.core.get_draft(&draft.id).is_ok());
    assert_eq!(
        fx.core.outbox_delete_failed(&id()).unwrap_err().code,
        ErrorCode::NotFound
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn transient_failures_back_off_on_schedule_and_then_succeed() {
    let fx = fixture();
    let port = dead_port().await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 0);

    let waits = [30u64, 60, 120, 300, 600, 1800, 1800];
    let mut server_seen = None;
    for (index, expected) in waits.iter().enumerate() {
        let attempts = index as u32 + 1;
        let queued = fx
            .until(&item.id, "requeue", |i| {
                i.state == OutboxState::Queued
                    && i.attempts == attempts
                    && i.next_attempt_at.is_some()
            })
            .await;
        let due =
            crate::send::clock::parse_stamp(queued.next_attempt_at.as_ref().unwrap()).unwrap();
        assert_eq!(
            (due - fx.clock.now()).num_seconds() as u64,
            *expected,
            "attempt {attempts}"
        );
        assert_eq!(queued.error.as_ref().unwrap().reason, "connect");
        if index == 0 {
            // Attempt 1 verified genuine TCP refusal on a dead port. Bring the
            // listener up now and drop the next 6 connections before TLS so
            // attempts 2..=7 still report `connect` without paying 6x4s of
            // Windows loopback TCP refusal timeouts, then attempt 8 succeeds.
            let mut script = Script::new(Mode::Implicit(fx.tls.server.clone()));
            script.password = PASSWORD;
            script.drop_before_greeting =
                Arc::new(std::sync::atomic::AtomicUsize::new(waits.len() - 1));
            let (_, seen) = fake_server::start_at(port, script).await;
            server_seen = Some(seen);
        }
        // Just before it is due nothing happens.
        fx.clock.advance(Duration::from_secs(expected - 1));
        fx.settle().await;
        assert_eq!(fx.core.outbox_read(&item.id).unwrap().attempts, attempts);
        if index + 1 < waits.len() {
            fx.clock.advance(Duration::from_secs(1));
        }
    }
    let seen = server_seen.expect("server started after first refusal");
    fx.clock.advance(Duration::from_secs(1));
    let done = fx.reaches(&item.id, OutboxState::Accepted).await;
    assert_eq!(done.attempts, 8);
    assert_eq!(connections(&seen), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn retries_stop_after_24_hours() {
    let fx = fixture();
    let account = fx.account("lin@example.com", dead_port().await);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 0);
    fx.until(&item.id, "first failure", |i| {
        i.state == OutboxState::Queued && i.attempts == 1 && i.next_attempt_at.is_some()
    })
    .await;
    fx.clock.advance(Duration::from_secs(25 * 3600));
    let failed = fx.reaches(&item.id, OutboxState::Failed).await;
    assert_eq!(failed.error.unwrap().reason, "retryExhausted");
    assert_eq!(failed.attempts, 2);
    assert!(fx.core.get_draft(&draft.id).is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_now_skips_the_backoff() {
    let fx = fixture();
    let port = dead_port().await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 0);
    fx.until(&item.id, "first failure", |i| {
        i.state == OutboxState::Queued && i.attempts == 1
    })
    .await;
    let mut script = Script::new(Mode::Implicit(fx.tls.server.clone()));
    script.password = PASSWORD;
    let (_, seen) = fake_server::start_at(port, script).await;
    fx.settle().await;
    assert_eq!(connections(&seen), 0, "still waiting out the backoff");
    let waiting = fx.core.retry_outbox_now(&item.id).unwrap();
    assert_eq!(waiting.next_attempt_at, None);
    fx.reaches(&item.id, OutboxState::Accepted).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_final_reply_is_unknown_and_is_never_retried_automatically() {
    let fx = fixture();
    let (port, seen) = fx.server(|s| s.drop_after_body = true).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 0);
    let unknown = fx.reaches(&item.id, OutboxState::Unknown).await;
    assert!(unknown.data_started_at.is_some());
    assert_eq!(unknown.error.unwrap().reason, "unknown");
    fx.clock.advance(Duration::from_secs(1000 * 3600));
    fx.settle().await;
    assert_eq!(connections(&seen), 1);
    assert_eq!(data_count(&seen), 1);
    assert_eq!(
        fx.core.outbox_read(&item.id).unwrap().state,
        OutboxState::Unknown
    );
    // The draft stays locked while the outcome is unknown.
    let locked = serde_json::from_value(json!({
        "id": draft.id, "expectedRevision": draft.revision, "accountId": null,
        "to": [], "cc": [], "bcc": [], "subject": "", "bodyHtml": "",
    }))
    .unwrap();
    assert_eq!(
        fx.core.draft_update(locked).unwrap_err().code,
        ErrorCode::DraftLocked
    );
    assert_eq!(fx.core.list_outbox(None, false).unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_item_can_be_marked_sent() {
    let fx = fixture();
    let (port, _) = fx.server(|s| s.drop_after_body = true).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 0);
    fx.reaches(&item.id, OutboxState::Unknown).await;
    let request = ResolveUnknownRequest {
        id: item.id.clone(),
        resolution: UnknownResolution::MarkSent,
        client_mutation_id: id(),
    };
    for caller in [Caller::Model, Caller::Mcp] {
        assert_eq!(
            fx.core
                .resolve_unknown(caller, request.clone())
                .unwrap_err()
                .code,
            ErrorCode::Forbidden
        );
    }
    // The main window is interactive UI too.
    let done = fx
        .core
        .resolve_unknown(Caller::MainWindow, request.clone())
        .unwrap();
    assert_eq!(done.state, OutboxState::Accepted);
    assert_eq!(done.resolution, Some(OutboxResolution::MarkedSent));
    assert!(done.accepted_at.is_some());
    assert_eq!(
        fx.core.get_draft(&draft.id).unwrap_err().code,
        ErrorCode::NotFound
    );
    // A replay returns the same result; settling it again another way does not.
    assert_eq!(
        fx.core
            .resolve_unknown(Caller::Composer, request.clone())
            .unwrap()
            .id,
        item.id
    );
    let resend = ResolveUnknownRequest {
        resolution: UnknownResolution::Resend,
        client_mutation_id: id(),
        ..request
    };
    assert_eq!(
        fx.core
            .resolve_unknown(Caller::Composer, resend)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn resending_an_unknown_item_keeps_the_message_id_and_the_bytes() {
    let fx = fixture();
    let (lost, first_seen) = fx.server(|s| s.drop_after_body = true).await;
    let (good, second_seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", lost);
    let draft = fx.draft(&account);
    let item = fx.queue(&draft, 0);
    let unknown = fx.reaches(&item.id, OutboxState::Unknown).await;

    // The user points the account at a working server before resending.
    let mut value = Fx::account_config("lin@example.com", good, 1);
    value["imap"]["port"] = json!(account.connection.imap().unwrap().port);
    fx.core
        .update_account_connection(connection_update(&account.id, account.revision, value))
        .unwrap();
    let request = ResolveUnknownRequest {
        id: item.id.clone(),
        resolution: UnknownResolution::Resend,
        client_mutation_id: id(),
    };
    let next = fx
        .core
        .resolve_unknown(Caller::Composer, request.clone())
        .unwrap();
    assert_ne!(next.id, item.id);
    assert_eq!(next.message_id, unknown.message_id);
    let again = fx.core.resolve_unknown(Caller::Composer, request).unwrap();
    assert_eq!(again.id, next.id, "a replay does not queue a third attempt");
    fx.reaches(&next.id, OutboxState::Accepted).await;

    assert_eq!(
        first_seen.lock().unwrap().body,
        second_seen.lock().unwrap().body
    );
    let old = fx.core.outbox_read(&item.id).unwrap();
    assert_eq!(old.state, OutboxState::Unknown);
    assert_eq!(old.resolution, Some(OutboxResolution::Resent));
    assert_eq!(old.superseded_by.as_deref(), Some(next.id.as_str()));
    assert_eq!(fx.core.list_outbox(None, false).unwrap().len(), 0);
    assert_eq!(connections(&first_seen), 1);
    assert_eq!(data_count(&second_seen), 1);
    // The draft went away with the accepted resend.
    assert_eq!(
        fx.core.get_draft(&draft.id).unwrap_err().code,
        ErrorCode::NotFound
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_the_account_address_fails_unsent_items_but_a_new_route_does_not() {
    let fx = fixture();
    let (port, seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let (a, b) = (fx.draft(&account), fx.draft(&account));
    let (first, second) = (fx.queue(&a, 30), fx.queue(&b, 30));

    // A connection change alone keeps the queue and uses it from then on.
    let mut value = Fx::account_config("lin@example.com", port, 1);
    value["imap"]["port"] = json!(account.connection.imap().unwrap().port);
    value["smtp"]["username"] = json!("lin2");
    let updated = fx
        .core
        .update_account_connection(connection_update(&account.id, account.revision, value))
        .unwrap();
    fx.settle().await;
    assert_eq!(
        fx.core.outbox_read(&first.id).unwrap().state,
        OutboxState::Queued
    );

    let mut value = Fx::account_config("other@example.com", port, 1);
    value["imap"]["port"] = json!(account.connection.imap().unwrap().port);
    fx.core
        .update_account_connection(connection_update(&account.id, updated.revision, value))
        .unwrap();
    for item in [&first, &second] {
        let failed = fx.reaches(&item.id, OutboxState::Failed).await;
        assert_eq!(failed.error.unwrap().reason, "accountChanged");
    }
    fx.clock.advance(Duration::from_secs(3600));
    fx.settle().await;
    assert_eq!(connections(&seen), 0);
    assert!(fx.core.get_draft(&a.id).is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn one_accounts_stuck_server_does_not_block_another() {
    let fx = fixture_with(Timeouts::for_tests(Duration::from_secs(5)));
    let (stuck, stuck_seen) = fx.server(|s| s.stall = Some(Stage::Greeting)).await;
    let (fine, _) = fx.server(|_| {}).await;
    let slow = fx.account("slow@example.com", stuck);
    let quick = fx.account("quick@example.com", fine);
    let (a, b) = (fx.draft(&slow), fx.draft(&quick));
    let first = fx.queue(&a, 0);
    fx.until(&first.id, "connection", |_| connections(&stuck_seen) == 1)
        .await;
    let second = fx.queue(&b, 0);
    fx.reaches(&second.id, OutboxState::Accepted).await;
    assert_eq!(
        fx.core.outbox_read(&first.id).unwrap().state,
        OutboxState::Sending,
        "still waiting for its greeting"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn startup_recovers_interrupted_and_waiting_items() {
    let fx = fixture();
    let (port, seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let (a, b, c) = (fx.draft(&account), fx.draft(&account), fx.draft(&account));
    let waiting = fx.queue(&a, 30);
    let (interrupted, started) = (fx.queue(&b, 30), fx.queue(&c, 30));
    let Fx {
        dir,
        core,
        clock,
        tls,
        secrets,
        ..
    } = fx;
    drop(core);
    tokio::time::sleep(Duration::from_millis(100)).await;
    {
        let mut service =
            crate::accounts::AccountService::open(dir.path(), secrets.clone()).unwrap();
        service
            .force_sending_for_tests(&[(&interrupted.id, false), (&started.id, true)], t0())
            .unwrap();
    }
    let (core, events) = open_core(
        dir.path(),
        secrets,
        clock.clone(),
        &tls,
        Timeouts::for_tests(Duration::from_millis(500)),
    );
    assert_eq!(
        core.outbox_read(&interrupted.id).unwrap().state,
        OutboxState::Queued
    );
    assert_eq!(core.outbox_read(&interrupted.id).unwrap().attempts, 0);
    assert_eq!(
        core.outbox_read(&started.id).unwrap().state,
        OutboxState::Unknown
    );
    assert_eq!(
        core.outbox_read(&waiting.id).unwrap().state,
        OutboxState::Queued
    );
    assert!(events.lock().unwrap().iter().any(|event| matches!(
        event,
        CoreEvent::Outbox(changed) if changed.outbox_id == started.id && changed.state == OutboxState::Unknown
    )));
    // Queued items are picked up after the restart once their time comes.
    assert_eq!(connections(&seen), 0);
    clock.advance(Duration::from_secs(30));
    for id in [&waiting.id, &interrupted.id] {
        for _ in 0..500 {
            if core.outbox_read(id).unwrap().state == OutboxState::Accepted {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(core.outbox_read(id).unwrap().state, OutboxState::Accepted);
    }
    assert_eq!(data_count(&seen), 2);
    assert_eq!(
        core.outbox_read(&started.id).unwrap().state,
        OutboxState::Unknown
    );
}

fn blank_request(account: &Account) -> crate::CreateDraftRequest {
    serde_json::from_value(json!({
        "accountId": account.id, "to": [], "cc": [], "bcc": [],
        "subject": " ", "bodyHtml": "\n ", "clientMutationId": id(),
    }))
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn draft_operations_emit_events_and_blank_drafts_are_hidden() {
    let fx = fixture();
    let account = fx.account("lin@example.com", 1);
    let blank = fx.core.draft_create(blank_request(&account), "").unwrap();
    assert!(fx.core.draft_list(None).unwrap().is_empty());
    assert!(blank.is_blank());

    let update = |draft: &Draft, subject: &str| crate::UpdateDraftRequest {
        sender_address: None,
        id: draft.id.clone(),
        expected_revision: draft.revision,
        account_id: None,
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: subject.into(),
        body_html: String::new(),
        detach_thread: None,
    };
    let edited = fx.core.draft_update(update(&blank, "hi")).unwrap();
    assert_eq!(fx.core.draft_list(None).unwrap().len(), 1);
    let cleared = fx.core.draft_update(update(&edited, "")).unwrap();
    assert!(fx.core.draft_list(None).unwrap().is_empty());
    fx.core.draft_delete(&cleared.id).unwrap();

    let changes: Vec<DraftChange> = fx
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            CoreEvent::DraftChanged(changed) if changed.draft_id == blank.id => {
                assert_eq!(changed.account_id, account.id);
                Some(changed.change)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        changes,
        [
            DraftChange::Created,
            DraftChange::Updated,
            DraftChange::Updated,
            DraftChange::Deleted
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_the_core_purges_blank_drafts_only() {
    let fx = fixture();
    let account = fx.account("lin@example.com", 1);
    let blank = fx.core.draft_create(blank_request(&account), "").unwrap();
    let kept = fx.draft(&account);
    let Fx {
        dir,
        core,
        clock,
        tls,
        secrets,
        ..
    } = fx;
    drop(core);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (core, _) = open_core(
        dir.path(),
        secrets,
        clock,
        &tls,
        Timeouts::for_tests(Duration::from_millis(500)),
    );
    assert_eq!(
        core.get_draft(&blank.id).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(core.get_draft(&kept.id).is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn reopening_with_live_editors_preserves_blank_drafts_since_the_cutoff() {
    let fx = fixture();
    let account = fx.account("lin@example.com", 1);
    let stale = fx.core.draft_create(blank_request(&account), "").unwrap();
    let current = fx.core.draft_create(blank_request(&account), "").unwrap();
    let written = fx.draft(&account);
    store_connection(&fx)
        .execute(
            "UPDATE drafts SET updated_at = '2000-01-01T00:00:00.000Z' WHERE id IN (?1, ?2)",
            [&stale.id, &written.id],
        )
        .unwrap();
    drop(fx.core);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let core = MailxCore::open_with_options(
        fx.dir.path(),
        fx.secrets,
        Handle::current(),
        Arc::new(|_: &CoreEvent| {}),
        crate::CoreOpenOptions {
            retain_blank_drafts_since: Some(current.updated_at.parse().unwrap()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(core.get_draft(&current.id).is_ok());
    assert!(core.get_draft(&written.id).is_ok());
    assert_eq!(
        core.get_draft(&stale.id).unwrap_err().code,
        ErrorCode::NotFound
    );
}

fn store_connection(fx: &Fx) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(fx.dir.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    db
}

/// The blob file behind a snapshot hash, as the store lays it out.
fn snapshot_path(fx: &Fx, hash: &str) -> std::path::PathBuf {
    fx.dir.path().join("blobs").join(&hash[..2]).join(hash)
}

fn snapshot_of(fx: &Fx, item: &str) -> (Option<String>, Option<i64>) {
    store_connection(fx)
        .query_row(
            "SELECT snapshot_hash, snapshot_size FROM outbox WHERE id = ?1",
            [item],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

fn attached(fx: &Fx, draft: &Draft, name: &str, bytes: &[u8]) -> Draft {
    fx.core
        .add_attachment(
            crate::AddAttachmentRequest {
                draft_id: draft.id.clone(),
                expected_revision: draft.revision,
                file_name: name.to_owned(),
            },
            bytes,
        )
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn attachments_are_sent_from_the_frozen_snapshot_after_the_draft_is_gone() {
    let fx = fixture();
    let (port, seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let payload = b"%PDF-1.7 synthetic attachment bytes".to_vec();
    let draft = attached(&fx, &fx.draft(&account), "报告 终稿.pdf", &payload);
    assert_eq!(draft.attachments.len(), 1);
    let item = fx.queue(&draft, 30);
    assert_eq!(item.state, OutboxState::Queued);

    // Delete the draft out from under the queued item.
    store_connection(&fx)
        .execute("DELETE FROM drafts WHERE id = ?1", [&draft.id])
        .unwrap();
    let rows: i64 = store_connection(&fx)
        .query_row("SELECT COUNT(*) FROM draft_attachments", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 0, "the attachment references go with the draft");

    fx.clock.advance(Duration::from_secs(31));
    let done = fx.reaches(&item.id, OutboxState::Accepted).await;
    assert_eq!(done.draft_id, None);
    let body = seen.lock().unwrap().body.clone();
    let parsed = mail_parser::MessageParser::default().parse(&body).unwrap();
    assert_eq!(parsed.attachment_count(), 1);
    let part = parsed.attachment(0).unwrap();
    assert_eq!(part.attachment_name(), Some("报告 终稿.pdf"));
    assert_eq!(part.contents(), payload.as_slice());
    assert_eq!(body, fx.core.outbox_mime_for_tests(&item.id));
}

fn inline_attached(fx: &Fx, draft: &Draft, name: &str) -> (Draft, String) {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(3, 3, image::Rgb([9, 9, 9])))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let (draft, images) = fx
        .core
        .add_inline_images(
            &draft.id,
            draft.revision,
            vec![(name.to_owned(), png.get_ref().clone())],
        )
        .unwrap();
    (draft, images[0].content_id.clone())
}

fn with_body(fx: &Fx, draft: &Draft, body_html: String) -> Draft {
    fx.core
        .draft_update(crate::UpdateDraftRequest {
            sender_address: None,
            id: draft.id.clone(),
            expected_revision: draft.revision,
            account_id: None,
            to: draft.to.clone(),
            cc: vec![],
            bcc: vec![],
            subject: draft.subject.clone(),
            body_html,
            detach_thread: None,
        })
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn freezing_sends_only_referenced_inline_images_and_drops_dangling_references() {
    let fx = fixture();
    let port = dead_port().await;
    let account = fx.account("lin@example.com", port);
    let draft = attached(&fx, &fx.draft(&account), "a.pdf", b"%PDF-1.7");
    let (draft, used) = inline_attached(&fx, &draft, "used.png");
    // Adding the next file would otherwise drop `used`, which the saved body
    // does not show yet.
    let draft = with_body(&fx, &draft, format!("<p><img src=\"cid:{used}\"></p>"));
    let (draft, unused) = inline_attached(&fx, &draft, "unused.png");
    let dangling = "00000000000000000000000000000000@example.com";
    let body = format!(
        "<p>hi<img src=\"cid:{used}\"><img src=\"cid:{dangling}\" alt=\"ghost\"><img src=\"cid:{used}\"></p>"
    );
    let draft = with_body(&fx, &draft, body);
    let item = fx.queue(&draft, 30);
    let raw = fx.core.outbox_mime_for_tests(&item.id);
    let parsed = mail_parser::MessageParser::default().parse(&raw).unwrap();

    let text = String::from_utf8_lossy(&raw).into_owned();
    assert!(text.contains("Content-Type: multipart/mixed"));
    assert!(text.contains("Content-Type: multipart/related"));
    let sent: Vec<_> = parsed
        .attachments()
        .map(|part| part.attachment_name().unwrap().to_owned())
        .collect();
    assert_eq!(sent, ["used.png", "a.pdf"], "unused.png is not sent");
    assert_eq!(text.matches(&format!("Content-ID: <{used}>")).count(), 1);
    assert!(!text.contains(&unused));
    assert!(!text.contains(dangling), "the dangling <img> is removed");
    let html = parsed.body_html(0).unwrap();
    assert!(html.contains(&format!("cid:{used}")));
    let plain = parsed.body_text(0).unwrap();
    assert!(!plain.contains("ghost"));
    assert!(plain.contains("[used.png]"));
}

#[tokio::test(flavor = "multi_thread")]
async fn retries_send_the_identical_snapshot_bytes() {
    let fx = fixture();
    let port = dead_port().await;
    let account = fx.account("lin@example.com", port);
    let draft = attached(&fx, &fx.draft(&account), "a.bin", b"\x00\x01binary");
    let item = fx.queue(&draft, 0);
    let queued = fx
        .until(&item.id, "first requeue", |i| {
            i.state == OutboxState::Queued && i.error.is_some()
        })
        .await;
    let (hash, size) = snapshot_of(&fx, &item.id);
    let hash = hash.expect("a queued item always has its snapshot");
    assert_eq!(
        size,
        Some(fx.core.outbox_mime_for_tests(&item.id).len() as i64)
    );

    // The server comes up where connections were refused.
    let mut script = Script::new(Mode::Implicit(fx.tls.server.clone()));
    script.password = PASSWORD;
    let (_, seen) = fake_server::start_at(port, script).await;
    fx.clock.advance(Duration::from_secs(31));
    fx.reaches(&item.id, OutboxState::Accepted).await;
    assert_eq!(queued.attempts, 1);
    assert_eq!(snapshot_of(&fx, &item.id).0.as_deref(), Some(hash.as_str()));
    assert_eq!(
        seen.lock().unwrap().body,
        fx.core.outbox_mime_for_tests(&item.id)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_or_corrupt_snapshot_fails_before_any_data_is_sent() {
    for corrupt in [false, true] {
        let fx = fixture();
        let (port, seen) = fx.server(|_| {}).await;
        let account = fx.account("lin@example.com", port);
        let draft = attached(&fx, &fx.draft(&account), "a.bin", b"snapshot bytes");
        // The undo window keeps the worker away until the blob is damaged.
        let item = fx.queue(&draft, 30);
        let (hash, _) = snapshot_of(&fx, &item.id);
        let path = snapshot_path(&fx, hash.as_ref().unwrap());
        if corrupt {
            std::fs::write(&path, b"tampered").unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
        }
        fx.clock.advance(Duration::from_secs(31));

        let failed = fx.reaches(&item.id, OutboxState::Failed).await;
        assert_eq!(
            failed.error.as_ref().unwrap().reason,
            "snapshotMissing",
            "corrupt: {corrupt}"
        );
        assert_eq!(
            data_count(&seen),
            0,
            "no body may reach the server, corrupt: {corrupt}"
        );
        assert_eq!(
            fx.core.outbox_read(&item.id).unwrap().state,
            OutboxState::Failed,
            "a lost snapshot is never retried or rebuilt"
        );
        // The draft is editable again: its own attachment bytes are intact.
        assert_eq!(fx.core.get_draft(&draft.id).unwrap().attachments.len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_draft_aborts_the_freeze_and_leaves_no_queue_row() {
    let fx = fixture();
    let account = fx.account("lin@example.com", 9);
    let draft = attached(&fx, &fx.draft(&account), "a.bin", b"bytes");
    let request = Fx::request(&draft);
    let service = fx.core.service_for_tests();

    let plan = {
        let service = service.lock().unwrap();
        service.prepare_send(&request, 0).unwrap()
    };
    let crate::accounts::outbox::SendPlan::Build(build) = plan else {
        panic!("a fresh draft is not a replay")
    };
    let frozen = build.freeze().unwrap();

    // A body edit between the two phases moves the revision on.
    fx.core
        .draft_update(
            serde_json::from_value(json!({
                "id": draft.id, "expectedRevision": draft.revision, "accountId": null,
                "to": [{"name": null, "address": "li@example.org"}], "cc": [], "bcc": [],
                "subject": "edited meanwhile", "bodyHtml": "x",
            }))
            .unwrap(),
        )
        .unwrap();
    let error = service
        .lock()
        .unwrap()
        .commit_send(&request, 0, &build, frozen, t0())
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(fx.core.list_outbox(None, true).unwrap().is_empty());
    assert!(!fx.core.get_draft(&draft.id).unwrap().attachments.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_requeue_releases_the_superseded_items_snapshot() {
    let fx = fixture();
    let (port, seen) = fx
        .server(|script| {
            script.replies.insert(Stage::Mail, "554 5.7.1 nope");
        })
        .await;
    let account = fx.account("lin@example.com", port);
    let draft = attached(&fx, &fx.draft(&account), "a.bin", b"bytes");
    let first = fx.queue(&draft, 0);
    fx.reaches(&first.id, OutboxState::Failed).await;
    let (hash, _) = snapshot_of(&fx, &first.id);
    assert!(
        hash.is_some(),
        "a failed item keeps its snapshot until replaced"
    );

    let editable = fx.core.get_draft(&draft.id).unwrap();
    let second = fx.queue(&editable, 0);
    let released: (Option<String>, Option<String>) = store_connection(&fx)
        .query_row(
            "SELECT snapshot_hash, snapshot_released_at FROM outbox WHERE id = ?1",
            [&first.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(released.0, None);
    assert!(released.1.is_some());
    assert!(snapshot_of(&fx, &second.id).0.is_some());
    assert!(seen.lock().unwrap().connections >= 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn authorized_tool_callers_send_and_replay_after_the_draft_is_consumed() {
    for caller in [Caller::Mcp, Caller::Model] {
        let fx = fixture();
        let (port, seen) = fx.server(|_| {}).await;
        let account = fx.account("sender@example.test", port);
        let draft = fx.draft(&account);
        let request = Fx::request(&draft);
        let first = fx
            .core
            .queue_send_scoped(
                caller,
                request.clone(),
                0,
                Some(std::slice::from_ref(&account.id)),
            )
            .unwrap();
        fx.reaches(&first.id, OutboxState::Accepted).await;
        assert_eq!(
            fx.core.get_draft(&draft.id).unwrap_err().code,
            ErrorCode::NotFound
        );
        let replay = fx
            .core
            .queue_send_scoped(
                caller,
                request.clone(),
                0,
                Some(std::slice::from_ref(&account.id)),
            )
            .unwrap();
        assert_eq!(replay.id, first.id);
        assert_eq!(replay.state, OutboxState::Accepted);
        assert_eq!(data_count(&seen), 1);
        assert_eq!(
            fx.core
                .queue_send_scoped(caller, request, 0, Some(&[]))
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_alias_sends_with_its_own_from_reply_to_and_envelope() {
    let fx = fixture();
    let (port, account_seen) = fx.server(|_| {}).await;
    let (own_port, seen) = fx
        .server(|s| {
            s.password = "alias-password";
            s.size = Some(8_000_000);
        })
        .await;
    let account = fx.account("lin@example.com", port);
    let identities = fx
        .core
        .identity_save(
            serde_json::from_value(json!({
                "accountId": account.id, "address": "Sales@Example.net",
                "senderName": "Lin Sales", "replyTo": "team@example.net",
                "bcc": ["archive@example.org"],
            }))
            .unwrap(),
        )
        .unwrap();
    let draft = fx
        .core
        .draft_create(
            serde_json::from_value(json!({
                "accountId": account.id, "senderAddress": "sales@example.net",
                "to": [{"name": null, "address": "li@example.org"}],
                "cc": [], "bcc": [], "subject": "hi", "bodyHtml": "hello",
                "clientMutationId": id(),
            }))
            .unwrap(),
            "",
        )
        .unwrap();
    assert_eq!(draft.sender_address.as_deref(), Some("Sales@Example.net"));
    let item = fx.queue(&draft, 30);
    let alias = identities
        .iter()
        .find(|i| !i.is_primary)
        .unwrap()
        .id
        .as_deref()
        .unwrap();
    fx.set_alias_smtp(
        &account,
        alias,
        own_port,
        json!({"action":"replace","value":"alias-password"}),
    );
    fx.clock.advance(Duration::from_secs(31));
    assert_eq!(item.recipients, ["li@example.org"]);
    let done = fx.reaches(&item.id, OutboxState::Accepted).await;
    assert_eq!(connections(&account_seen), 0);
    assert_eq!(
        seen.lock().unwrap().auth_username.as_deref(),
        Some("alias-login")
    );
    assert_eq!(
        fx.core
            .attachment_policy(&account.id)
            .unwrap()
            .server_limit_mb,
        None
    );
    assert!(
        done.message_id.ends_with("@Example.net>"),
        "{}",
        done.message_id
    );
    let log = seen.lock().unwrap().log.clone();
    assert!(
        log.iter()
            .any(|entry| entry == "RCPT TO:<archive@example.org>")
    );
    assert!(
        log.iter()
            .any(|entry| entry.starts_with("MAIL FROM:<Sales@Example.net>")),
        "{log:?}"
    );
    let mime = fx.core.outbox_mime_for_tests(&item.id);
    assert!(!String::from_utf8_lossy(&mime).contains("archive@example.org"));
    let parsed = mail_parser::MessageParser::default().parse(&mime).unwrap();
    let from = parsed.from().unwrap().first().unwrap();
    assert_eq!(from.address(), Some("Sales@Example.net"));
    assert_eq!(from.name(), Some("Lin Sales"));
    let reply_to = parsed.reply_to().unwrap().first().unwrap();
    assert_eq!(reply_to.address(), Some("team@example.net"));

    // A draft from the primary address has no Reply-To.
    let primary = fx.draft(&account);
    assert_eq!(primary.sender_address, None);
    let item = fx.queue(&primary, 0);
    assert_eq!(item.recipient_count, 1);
    fx.reaches(&item.id, OutboxState::Accepted).await;
    assert_eq!(connections(&account_seen), 1);
    let mime = fx.core.outbox_mime_for_tests(&item.id);
    let parsed = mail_parser::MessageParser::default().parse(&mime).unwrap();
    assert!(parsed.reply_to().is_none());
    assert_eq!(
        parsed.from().unwrap().first().unwrap().address(),
        Some("lin@example.com")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn wildcard_smtp_uses_the_account_proxy_and_its_removal_applies_to_queued_mail() {
    let fx = fixture();
    let (port, account_seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let (alias_port, alias_seen) = fx.server(|s| s.password = "alias-password").await;
    let wildcard = fx.smtp_alias(&account, "*@example.net");
    fx.set_alias_smtp(
        &account,
        &wildcard,
        alias_port,
        json!({"action":"replace","value":"alias-password"}),
    );
    let draft = fx.draft_from(&account, Some("orders@example.net"));
    let (proxy, targets) = crate::net::test_support::fake_socks5(alias_port).await;
    fx.set_socks_route(&account, proxy);
    let item = fx.queue(&draft, 0);
    fx.reaches(&item.id, OutboxState::Accepted).await;
    assert!(
        targets
            .lock()
            .unwrap()
            .contains(&format!("localhost:{alias_port}"))
    );
    assert!(fake_server::saw(
        &alias_seen,
        "MAIL FROM:<orders@example.net>"
    ));
    assert_eq!(connections(&account_seen), 0);

    let queued = fx.queue(&fx.draft_from(&account, Some("billing@example.net")), 30);
    fx.core
        .identity_remove_smtp(crate::IdentitySmtpTarget {
            account_id: account.id.clone(),
            identity_id: wildcard,
        })
        .unwrap();
    let (proxy, targets) = crate::net::test_support::fake_socks5(port).await;
    fx.set_socks_route(&fx.core.get_account(&account.id).unwrap(), proxy);
    fx.clock.advance(Duration::from_secs(31));
    fx.reaches(&queued.id, OutboxState::Accepted).await;
    assert!(
        targets
            .lock()
            .unwrap()
            .contains(&format!("localhost:{port}"))
    );
    assert!(fake_server::saw(
        &account_seen,
        "MAIL FROM:<billing@example.net>"
    ));
    assert_eq!(data_count(&alias_seen), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn alias_smtp_failures_never_connect_to_the_account_server() {
    use crate::secrets::SecretStore;
    for reason in [
        "authRejected",
        "connect",
        "credentialMissing",
        "credentialUntrusted",
        "tlsVerification",
        "proxy",
    ] {
        let fx = fixture();
        let (port, account_seen) = fx.server(|_| {}).await;
        let account = fx.account("lin@example.com", port);
        let alias = fx.smtp_alias(&account, "a@example.net");
        let (alias_port, alias_seen) = fx
            .server(|s| {
                if reason == "tlsVerification" {
                    s.mode = Mode::Implicit(TestTls::for_names(&["localhost"]).server);
                }
            })
            .await;
        let target = if reason == "connect" {
            dead_port().await
        } else {
            alias_port
        };
        fx.set_alias_smtp(
            &account,
            &alias,
            target,
            json!({"action":"replace","value":"alias-password"}),
        );
        match reason {
            "credentialMissing" => {
                let key: String = store_connection(&fx).query_row(
                    "SELECT p.secret_ref FROM identity_smtp s JOIN auth_profiles p ON p.id=s.auth_profile_id WHERE s.identity_id=?1",
                    [&alias], |row| row.get(0)).unwrap();
                fx.secrets.delete(&key).unwrap();
            }
            "credentialUntrusted" => fx.set_alias_smtp(
                &account,
                &alias,
                dead_port().await,
                json!({"action":"keep"}),
            ),
            "proxy" => fx.set_socks_route(&account, dead_port().await),
            _ => {}
        }
        let item = fx.queue(&fx.draft_from(&account, Some("a@example.net")), 0);
        let settled = fx.until(&item.id, reason, |i| i.error.is_some()).await;
        let error = settled.error.unwrap().reason;
        assert_eq!(error, reason);
        assert_eq!(connections(&account_seen), 0, "{reason}");
        if matches!(
            reason,
            "credentialUntrusted" | "credentialMissing" | "proxy"
        ) {
            assert_eq!(connections(&alias_seen), 0, "{reason}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_alias_is_not_sent_from() {
    let fx = fixture();
    let (port, seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let save = |address: &str| {
        fx.core
            .identity_save(
                serde_json::from_value(json!({"accountId": account.id, "address": address}))
                    .unwrap(),
            )
            .unwrap()
    };
    let with_alias = |address: &str| {
        fx.core
            .draft_create(
                serde_json::from_value(json!({
                    "accountId": account.id, "senderAddress": address,
                    "to": [{"name": null, "address": "li@example.org"}],
                    "cc": [], "bcc": [], "subject": "hi", "bodyHtml": "hello",
                    "clientMutationId": id(),
                }))
                .unwrap(),
                "",
            )
            .unwrap()
    };
    let alias_id = |list: &[crate::SenderIdentity], address: &str| {
        list.iter()
            .find(|identity| identity.address == address)
            .unwrap()
            .id
            .clone()
            .unwrap()
    };

    // Removed before queueing: the queue refuses; nothing falls back to the primary.
    let list = save("a@example.com");
    let draft = with_alias("a@example.com");
    fx.core
        .identity_delete(&alias_id(&list, "a@example.com"))
        .unwrap();
    let error = fx
        .core
        .queue_send(Caller::Composer, Fx::request(&draft), 0)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::SenderUnavailable);

    // Removed while queued: the item fails like an address change.
    let list = save("b@example.com");
    let draft = with_alias("b@example.com");
    let item = fx.queue(&draft, 30);
    fx.core
        .identity_delete(&alias_id(&list, "b@example.com"))
        .unwrap();
    fx.clock.advance(Duration::from_secs(60));
    let failed = fx.reaches(&item.id, OutboxState::Failed).await;
    assert_eq!(failed.error.unwrap().reason, "accountChanged");
    assert_eq!(connections(&seen), 0);

    let list = save("*@company.test");
    let draft = with_alias("staff@company.test");
    let item = fx.queue(&draft, 30);
    fx.core
        .identity_delete(&alias_id(&list, "*@company.test"))
        .unwrap();
    fx.clock.advance(Duration::from_secs(60));
    let failed = fx.reaches(&item.id, OutboxState::Failed).await;
    assert_eq!(failed.error.unwrap().reason, "accountChanged");
    assert!(!fx.core.draft_locked(&draft.id).unwrap());
    assert_eq!(connections(&seen), 0);

    // Remove the alias as the claim commits, after the queue's first ownership check.
    save("*@race.test");
    let draft = with_alias("new@race.test");
    let item = fx.queue(&draft, 30);
    let db = rusqlite::Connection::open(fx.dir.path().join("mailx.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER remove_claimed_alias AFTER UPDATE OF state ON outbox
        WHEN NEW.state = 'sending' BEGIN
            DELETE FROM sender_identities WHERE account_id = NEW.account_id AND address = '*@race.test';
        END;").unwrap();
    fx.clock.advance(Duration::from_secs(60));
    let failed = fx.reaches(&item.id, OutboxState::Failed).await;
    assert_eq!(failed.attempts, 1);
    assert_eq!(failed.error.unwrap().reason, "accountChanged");
    assert!(!fx.core.draft_locked(&draft.id).unwrap());
    assert_eq!(connections(&seen), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn wildcard_auto_bcc_is_frozen_and_deduplicated_in_the_envelope_only() {
    let fx = fixture();
    let (port, seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let list = fx.core.identity_save(serde_json::from_value(json!({
        "accountId": account.id, "address": "*@Example.net",
        "senderName": "Support", "replyTo": "desk@example.net",
        "bcc": ["TO@example.org", "CC@example.org", "BCC@example.org", "archive@example.org"]
    })).unwrap()).unwrap();
    let draft = fx
        .core
        .draft_create(
            serde_json::from_value(json!({
                "accountId": account.id, "senderAddress": "Support@Example.net",
                "to": [{"address": "to@example.org"}], "cc": [{"address": "cc@example.org"}],
                "bcc": [{"address": "bcc@example.org"}], "subject": "hi", "bodyHtml": "hello",
                "clientMutationId": id(),
            }))
            .unwrap(),
            "",
        )
        .unwrap();
    let item = fx.queue(&draft, 30);
    assert_eq!(fx.core.get_draft(&draft.id).unwrap(), draft);
    assert_eq!(item.recipient_count, 3);
    assert_eq!(
        item.recipients,
        ["to@example.org", "cc@example.org", "bcc@example.org"]
    );
    fx.core.identity_save(serde_json::from_value(json!({
        "accountId": account.id, "id": list.iter().find(|identity| identity.is_wildcard).unwrap().id,
        "address": "*@example.net", "bcc": ["changed@example.org"]
    })).unwrap()).unwrap();
    fx.clock.advance(Duration::from_secs(60));
    fx.reaches(&item.id, OutboxState::Accepted).await;
    let mime = fx.core.outbox_mime_for_tests(&item.id);
    let parsed = mail_parser::MessageParser::default().parse(&mime).unwrap();
    let from = parsed.from().unwrap().first().unwrap();
    assert_eq!(from.address(), Some("Support@Example.net"));
    assert_eq!(from.name(), Some("Support"));
    assert_eq!(
        parsed.reply_to().unwrap().first().unwrap().address(),
        Some("desk@example.net")
    );
    assert!(parsed.bcc().is_none());
    assert!(!String::from_utf8_lossy(&mime).contains("archive@example.org"));
    let log = seen.lock().unwrap();
    let recipients: Vec<_> = log
        .log
        .iter()
        .filter(|line| line.starts_with("RCPT TO:"))
        .collect();
    assert_eq!(
        recipients,
        [
            "RCPT TO:<to@example.org>",
            "RCPT TO:<cc@example.org>",
            "RCPT TO:<bcc@example.org>",
            "RCPT TO:<archive@example.org>"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn scheduled_send_holds_until_time_stamps_date_hides_draft_and_delivers() {
    let fx = fixture();
    let (port, seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    assert_eq!(fx.core.draft_list(None).unwrap().len(), 1);

    let target = t0() + chrono::Duration::hours(5);
    let mut req = Fx::request(&draft);
    req.scheduled_at = Some(target.to_rfc3339());
    // Even with a 30s undo setting, scheduled_at controls not_before directly.
    let item = fx
        .core
        .queue_send(Caller::Composer, req.clone(), 30)
        .unwrap();
    assert_eq!(item.state, OutboxState::Queued);
    assert_eq!(
        item.scheduled_at.as_deref(),
        Some(crate::send::clock::stamp(target).as_str())
    );
    assert_eq!(item.not_before, crate::send::clock::stamp(target));
    // Queued draft leaves the UI drafts list while in Outbox.
    assert!(fx.core.draft_list(None).unwrap().is_empty());

    // Frozen MIME Date header carries the scheduled timestamp, not enqueue time.
    let mime = fx.core.outbox_mime_for_tests(&item.id);
    let parsed = mail_parser::MessageParser::default().parse(&mime).unwrap();
    assert_eq!(parsed.date().unwrap().to_timestamp(), target.timestamp());

    // Advance partway: still queued and untouched on SMTP.
    fx.clock.advance(Duration::from_secs(4 * 3600));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        fx.core.outbox_read(&item.id).unwrap().state,
        OutboxState::Queued
    );
    assert!(seen.lock().unwrap().log.is_empty());

    // Advance past scheduled time: delivers cleanly.
    fx.clock.advance(Duration::from_secs(3600));
    fx.reaches(&item.id, OutboxState::Accepted).await;
    assert!(!seen.lock().unwrap().log.is_empty());

    // Idempotent replay with the same clientMutationId still succeeds after scheduledAt passed.
    let replayed = fx.core.queue_send(Caller::Composer, req, 30).unwrap();
    assert_eq!(replayed.id, item.id);
}

#[tokio::test(flavor = "multi_thread")]
async fn scheduled_send_rejects_past_malformed_and_far_future_times() {
    let fx = fixture();
    let account = fx.account("lin@example.com", 1);
    let draft = fx.draft(&account);

    for bad in [
        "not-a-timestamp".to_owned(),
        t0().to_rfc3339(),
        (t0() - chrono::Duration::minutes(1)).to_rfc3339(),
        (t0() + chrono::Duration::days(367)).to_rfc3339(),
    ] {
        let mut req = Fx::request(&draft);
        req.scheduled_at = Some(bad);
        let err = fx.core.queue_send(Caller::Composer, req, 0).unwrap_err();
        assert_eq!(err.code, ErrorCode::Validation);
        assert_eq!(err.field.as_deref(), Some("scheduledAt"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn scheduled_cancel_unlocks_draft_and_outbox_delete_removes_both() {
    let fx = fixture();
    let account = fx.account("lin@example.com", 1);
    let draft = fx.draft(&account);

    let target = t0() + chrono::Duration::hours(3);
    let mut req = Fx::request(&draft);
    req.scheduled_at = Some(target.to_rfc3339());
    let first = fx.core.queue_send(Caller::Composer, req, 0).unwrap();
    assert!(fx.core.draft_list(None).unwrap().is_empty());

    // Canceling restores the draft to draft_list.
    let canceled = fx.core.outbox_cancel(&first.id).unwrap();
    assert_eq!(canceled.state, OutboxState::Canceled);
    assert_eq!(fx.core.draft_list(None).unwrap().len(), 1);

    // Reschedule, then delete via outbox_delete: both outbox row and draft vanish.
    let mut req2 = Fx::request(&draft);
    req2.scheduled_at = Some(target.to_rfc3339());
    let second = fx.core.queue_send(Caller::Composer, req2, 0).unwrap();
    fx.core.outbox_delete(&second.id).unwrap();
    assert!(fx.core.draft_list(None).unwrap().is_empty());
    assert!(fx.core.list_outbox(None, false).unwrap().is_empty());
    assert_eq!(
        fx.core.get_draft(&draft.id).unwrap_err().code,
        ErrorCode::NotFound
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn outbox_send_now_clears_schedule_rewrites_date_and_delivers_immediately() {
    let fx = fixture();
    let (port, _seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);

    let target = t0() + chrono::Duration::days(2);
    let mut req = Fx::request(&draft);
    req.scheduled_at = Some(target.to_rfc3339());
    let queued = fx.core.queue_send(Caller::Composer, req, 0).unwrap();
    assert!(queued.scheduled_at.is_some());

    let updated = fx.core.outbox_send_now(&queued.id).unwrap();
    assert!(updated.scheduled_at.is_none());
    assert_eq!(updated.not_before, crate::send::clock::stamp(t0()));

    let mime = fx.core.outbox_mime_for_tests(&queued.id);
    let parsed = mail_parser::MessageParser::default().parse(&mime).unwrap();
    assert_eq!(parsed.date().unwrap().to_timestamp(), t0().timestamp());

    fx.reaches(&queued.id, OutboxState::Accepted).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_now_on_future_scheduled_item_does_not_exhaust_retry_window() {
    let fx = fixture();
    let account = fx.account("lin@example.com", dead_port().await);
    let draft = fx.draft(&account);

    let target = t0() + chrono::Duration::hours(72);
    let mut req = Fx::request(&draft);
    req.scheduled_at = Some(target.to_rfc3339());
    let queued = fx.core.queue_send(Caller::Composer, req, 0).unwrap();

    // Calling retry_now days before scheduled_at must not stamp retry_started_at early.
    fx.core.retry_outbox_now(&queued.id).unwrap();
    fx.clock.advance(Duration::from_secs(72 * 3600 + 5));

    let retried = fx
        .until(&queued.id, "requeued after first transient error", |i| {
            i.state == OutboxState::Queued && i.attempts == 1 && i.next_attempt_at.is_some()
        })
        .await;
    assert_eq!(retried.state, OutboxState::Queued);
}

#[tokio::test(flavor = "multi_thread")]
async fn pre_data_crash_on_first_attempt_and_offline_downtime_preserve_retry_window() {
    let fx = fixture();
    let account = fx.account("lin@example.com", dead_port().await);
    let draft = fx.draft(&account);
    let target = t0() + chrono::Duration::hours(1);
    let mut req = Fx::request(&draft);
    req.scheduled_at = Some(target.to_rfc3339());
    let queued = fx.core.queue_send(Caller::Composer, req, 0).unwrap();

    let Fx {
        dir,
        core,
        clock,
        tls,
        secrets,
        ..
    } = fx;
    drop(core);
    tokio::time::sleep(Duration::from_millis(100)).await;
    {
        let mut service =
            crate::accounts::AccountService::open(dir.path(), secrets.clone()).unwrap();
        service
            .force_sending_for_tests(&[(&queued.id, false)], target)
            .unwrap();
    }

    // Reopen 30 hours later; first pre-DATA crash must reset retry_started_at so
    // a transient failure at startup requeues instead of immediately failing.
    clock.advance(Duration::from_secs(31 * 3600));
    let (core, _events) = open_core(
        dir.path(),
        secrets,
        clock.clone(),
        &tls,
        Timeouts::for_tests(Duration::from_millis(500)),
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let item = core.outbox_read(&queued.id).unwrap();
        if item.state == OutboxState::Queued && item.attempts == 1 && item.next_attempt_at.is_some()
        {
            break;
        }
        assert_ne!(
            item.state,
            OutboxState::Failed,
            "recovered pre-DATA attempt must not fail with retryExhausted: {:?}",
            item.error
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out: {item:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn overdue_scheduled_send_refreshes_date_header_on_catchup() {
    let fx = fixture();
    let (port, seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);

    let target = t0() + chrono::Duration::hours(1);
    let mut req = Fx::request(&draft);
    req.scheduled_at = Some(target.to_rfc3339());
    let queued = fx.core.queue_send(Caller::Composer, req, 0).unwrap();

    // Advance 2 days past scheduled_at (simulating app closed across the weekend).
    fx.clock.advance(Duration::from_secs(49 * 3600));
    let expected_send_time = fx.clock.now();
    fx.reaches(&queued.id, OutboxState::Accepted).await;

    let delivered = seen.lock().unwrap().body.clone();
    let parsed = mail_parser::MessageParser::default()
        .parse(&delivered)
        .unwrap();
    let date_ts = parsed.date().unwrap().to_timestamp();
    assert!(
        (date_ts - expected_send_time.timestamp()).abs() <= 2,
        "overdue catch-up Date header should reflect actual send time, got {date_ts} vs {}",
        expected_send_time.timestamp()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn superseded_failed_item_stays_hidden_after_reschedule_cancel_and_cannot_delete_draft() {
    let fx = fixture();
    let (draft, old_failed) = failed_item(&fx).await;

    let editable = fx.core.get_draft(&draft.id).unwrap();
    let target = t0() + chrono::Duration::hours(4);
    let mut req = Fx::request(&editable);
    req.scheduled_at = Some(target.to_rfc3339());
    let scheduled = fx.core.queue_send(Caller::Composer, req, 0).unwrap();

    // Canceling the newer scheduled send must NOT resurrect the superseded failed row.
    fx.core.outbox_cancel(&scheduled.id).unwrap();
    assert!(fx.core.list_outbox(None, false).unwrap().is_empty());
    assert_eq!(fx.core.draft_list(None).unwrap().len(), 1);

    // Deleting the stale failed id must fail with Conflict and keep the draft intact.
    assert_eq!(
        fx.core
            .outbox_delete_failed(&old_failed.id)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert!(fx.core.get_draft(&draft.id).is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn accepted_reply_and_forward_mark_source_messages_and_queue_writeback() {
    let fx = fixture();
    let (port, _) = fx.server(|_| {}).await;
    let account = fx.account("me@example.test", port);

    // Seed an inbox folder and three received messages directly in SQLite.
    let folder_id = id();
    let msg_reply = id();
    let msg_forward = id();
    let msg_cancel = id();
    let now = t0().to_rfc3339();
    {
        let db = store_connection(&fx);
        let source_id: String = db
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [&account.id],
                |row| row.get(0),
            )
            .unwrap();
        db.execute(
            "INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable, attributes, unread_count, total_count, synced_at)
             VALUES (?1, ?2, ?3, 'INBOX', 'INBOX', 'inbox', 1, '[]', 3, 3, ?4)",
            rusqlite::params![&folder_id, &account.id, &source_id, &now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO folder_sync_cursors(folder_id, uid_validity, window_start, window_capped, backfill_done, history_complete, highest_uid, updated_at)
             VALUES (?1, 9, '2026-10-01', 0, 1, 1, 10, ?2)",
            rusqlite::params![&folder_id, &now],
        )
        .unwrap();
        for (uid, mid, header, subject) in [
            (1_i64, &msg_reply, "orig-reply@example.test", "Please reply"),
            (
                2_i64,
                &msg_forward,
                "orig-fwd@example.test",
                "Please forward",
            ),
            (
                3_i64,
                &msg_cancel,
                "orig-cancel@example.test",
                "Will cancel",
            ),
        ] {
            db.execute(
                "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                    message_id_header, subject, from_name, from_address, to_addresses, cc_addresses,
                    reply_to_addresses, received_at, sent_at, size, is_read, is_flagged, flags,
                    has_attachment, remote_state, updated_at, body_state, preview_state, preview)
                 VALUES (?1, ?2, ?3, ?4, 9, ?5, ?6, ?7, 'Alice', 'alice@example.test',
                    '[{\"name\":null,\"address\":\"me@example.test\"}]', '[]', '[]', ?8, ?8, 128,
                    1, 0, '[\"\\\\Seen\"]', 0, 'present', ?8, 'missing', 'ready', 'Hello')",
                rusqlite::params![mid, &account.id, &source_id, &folder_id, uid, header, subject, &now],
            )
            .unwrap();
        }
    }
    let raw =
        b"From: Alice <alice@example.test>\r\nTo: me@example.test\r\nSubject: Hi\r\n\r\nHello\r\n";
    let blobs = fx.core.accounts().unwrap().body_blobs();
    let blob = blobs.put(raw).unwrap();
    for mid in [&msg_reply, &msg_forward, &msg_cancel] {
        let rendered = crate::mail::render::render(raw, mid).unwrap();
        let mut service = fx.core.accounts().unwrap();
        let identity = service.body_identity(mid).unwrap();
        assert!(service.body_begin(&identity).unwrap());
        assert!(service.body_commit(&identity, &blob, &rendered).unwrap());
    }

    // 1. Reply draft accepted -> is_replied = true, MailStateChanged emitted, \Answered queued.
    let reply_draft = fx
        .core
        .create_draft_from_localized(
            crate::drafts::types::CreateDraftFromRequest {
                email_id: msg_reply.clone(),
                kind: crate::drafts::types::DraftKind::Reply,
                client_mutation_id: id(),
                sender_address: None,
                signature: None,
                template: None,
                quoted_text: None,
            },
            crate::SupportedLocale::En,
        )
        .unwrap();
    let reply_outbox = fx.queue(&reply_draft, 0);
    fx.reaches(&reply_outbox.id, OutboxState::Accepted).await;

    let replied_summary = fx.core.get_email(&msg_reply).unwrap().summary;
    assert!(replied_summary.is_replied);
    assert!(!replied_summary.is_forwarded);
    assert!(
        !replied_summary.pending_changes,
        "pending_changes only tracks read/star so auto-mark-as-read is unaffected"
    );
    let reply_flag: (String, i64, String) = store_connection(&fx)
        .query_row(
            "SELECT flag, wanted, state FROM flag_changes WHERE message_id = ?1",
            [&msg_reply],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(reply_flag, ("answered".into(), 1, "pending".into()));
    assert!(fx.events.lock().unwrap().iter().any(|event| matches!(
        event,
        CoreEvent::MailStateChanged(changed)
            if changed.kind == crate::events::MailStateChangeKind::Flags
                && changed.email_ids.contains(&msg_reply)
    )));

    // 2. Forward draft accepted -> is_forwarded = true, $Forwarded queued.
    let fwd_draft = fx
        .core
        .create_draft_from_localized(
            crate::drafts::types::CreateDraftFromRequest {
                email_id: msg_forward.clone(),
                kind: crate::drafts::types::DraftKind::Forward,
                client_mutation_id: id(),
                sender_address: None,
                signature: None,
                template: None,
                quoted_text: None,
            },
            crate::SupportedLocale::En,
        )
        .unwrap();
    let fwd_draft = fx
        .core
        .draft_update(crate::drafts::types::UpdateDraftRequest {
            id: fwd_draft.id.clone(),
            expected_revision: fwd_draft.revision,
            account_id: None,
            sender_address: None,
            to: vec![crate::mail::MailAddress {
                name: None,
                address: "bob@example.test".into(),
            }],
            cc: vec![],
            bcc: vec![],
            subject: fwd_draft.subject.clone(),
            body_html: "<p>FYI</p>".into(),
            detach_thread: None,
        })
        .unwrap();
    let fwd_outbox = fx.queue(&fwd_draft, 0);
    fx.reaches(&fwd_outbox.id, OutboxState::Accepted).await;

    let fwd_summary = fx.core.get_email(&msg_forward).unwrap().summary;
    assert!(!fwd_summary.is_replied);
    assert!(fwd_summary.is_forwarded);
    let fwd_flag: (String, i64, String) = store_connection(&fx)
        .query_row(
            "SELECT flag, wanted, state FROM flag_changes WHERE message_id = ?1",
            [&msg_forward],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(fwd_flag, ("forwarded".into(), 1, "pending".into()));

    // 3. Canceled during Undo Send window -> source stays unmarked, no flag_changes queued.
    let cancel_draft = fx
        .core
        .create_draft_from_localized(
            crate::drafts::types::CreateDraftFromRequest {
                email_id: msg_cancel.clone(),
                kind: crate::drafts::types::DraftKind::Reply,
                client_mutation_id: id(),
                sender_address: None,
                signature: None,
                template: None,
                quoted_text: None,
            },
            crate::SupportedLocale::En,
        )
        .unwrap();
    let cancel_outbox = fx.queue(&cancel_draft, 30);
    fx.core.outbox_cancel(&cancel_outbox.id).unwrap();
    let cancel_summary = fx.core.get_email(&msg_cancel).unwrap().summary;
    assert!(!cancel_summary.is_replied);
    let cancel_count: i64 = store_connection(&fx)
        .query_row(
            "SELECT COUNT(*) FROM flag_changes WHERE message_id = ?1",
            [&msg_cancel],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cancel_count, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn resolving_unknown_reply_as_mark_sent_marks_source_replied() {
    let fx = fixture();
    let (port, _) = fx.server(|s| s.drop_after_body = true).await;
    let account = fx.account("me@example.test", port);

    let folder_id = id();
    let msg_id = id();
    let now = t0().to_rfc3339();
    {
        let db = store_connection(&fx);
        let source_id: String = db
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [&account.id],
                |row| row.get(0),
            )
            .unwrap();
        db.execute(
            "INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable, attributes, unread_count, total_count, synced_at)
             VALUES (?1, ?2, ?3, 'INBOX', 'INBOX', 'inbox', 1, '[]', 1, 1, ?4)",
            rusqlite::params![&folder_id, &account.id, &source_id, &now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                message_id_header, subject, from_name, from_address, to_addresses, cc_addresses,
                reply_to_addresses, received_at, sent_at, size, is_read, is_flagged, flags,
                has_attachment, remote_state, updated_at, body_state, preview_state, preview)
             VALUES (?1, ?2, ?3, ?4, 9, 1, 'unknown-orig@example.test', 'Unknown test',
                'Alice', 'alice@example.test', '[{\"name\":null,\"address\":\"me@example.test\"}]',
                '[]', '[]', ?5, ?5, 128, 1, 0, '[\"\\\\Seen\"]', 0, 'present', ?5, 'missing', 'ready', 'Hi')",
            rusqlite::params![&msg_id, &account.id, &source_id, &folder_id, &now],
        )
        .unwrap();
    }
    let raw = b"From: Alice <alice@example.test>\r\nTo: me@example.test\r\nSubject: Unknown\r\n\r\nHi\r\n";
    let blobs = fx.core.accounts().unwrap().body_blobs();
    let blob = blobs.put(raw).unwrap();
    let rendered = crate::mail::render::render(raw, &msg_id).unwrap();
    {
        let mut service = fx.core.accounts().unwrap();
        let identity = service.body_identity(&msg_id).unwrap();
        assert!(service.body_begin(&identity).unwrap());
        assert!(service.body_commit(&identity, &blob, &rendered).unwrap());
    }

    let reply_draft = fx
        .core
        .create_draft_from_localized(
            crate::drafts::types::CreateDraftFromRequest {
                email_id: msg_id.clone(),
                kind: crate::drafts::types::DraftKind::Reply,
                client_mutation_id: id(),
                sender_address: None,
                signature: None,
                template: None,
                quoted_text: None,
            },
            crate::SupportedLocale::En,
        )
        .unwrap();
    let item = fx.queue(&reply_draft, 0);
    fx.reaches(&item.id, OutboxState::Unknown).await;
    assert!(!fx.core.get_email(&msg_id).unwrap().summary.is_replied);

    fx.core
        .resolve_unknown(
            Caller::MainWindow,
            ResolveUnknownRequest {
                id: item.id.clone(),
                resolution: UnknownResolution::MarkSent,
                client_mutation_id: id(),
            },
        )
        .unwrap();
    assert!(fx.core.get_email(&msg_id).unwrap().summary.is_replied);
}
