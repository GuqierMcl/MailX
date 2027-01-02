//! Exercise the hosted outbound policy through real loopback protocols.

#[path = "outbound/notifications.rs"]
mod notifications;
mod support;
#[path = "outbound/web_push.rs"]
mod web_push;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use support::*;
use uuid::Uuid;

// Reuse the core's loopback maildrop, including its command history.
#[path = "../../core/src/pop3/fake_server.rs"]
#[allow(
    dead_code,
    reason = "The shared POP3 fixture also supports protocol failure tests"
)]
mod fake_pop3;

#[path = "../../core/src/smtp/fake_server.rs"]
#[allow(
    dead_code,
    reason = "The shared SMTP fixture also supports TLS and protocol failures"
)]
mod fake_smtp;

// The SMTP fixture imports its listener through crate::net::test_support.
mod net {
    pub(crate) mod test_support {
        use tokio::net::TcpListener;

        pub(crate) struct LoopbackListener;

        impl LoopbackListener {
            pub(crate) async fn bind(port: u16) -> std::io::Result<TcpListener> {
                TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await
            }
        }
    }
}

// A hosted process has one global outbound policy. Keep all tests changing it
// in this integration test binary and serialize their instance lifetimes.
static POLICY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn allow_loopback(harness: &Harness, owner: &Session) {
    let settings = harness.auth_data(owner.post(
        "/api/v1/rpc/instance_update_network",
        json!({"revision":0,"allowPrivateOutbound":false,"allowedPrivateHosts":["127.0.0.1"],"allowCustomProxies":false}),
    )).await;
    assert_eq!(settings["allowedPrivateHosts"], json!(["127.0.0.1"]));
}

async fn create_pop3_account(
    harness: &Harness,
    owner: &Session,
    smtp_port: Option<u16>,
) -> (String, fake_pop3::Seen) {
    create_with_maildrop(
        harness,
        owner,
        smtp_port,
        fake_pop3::Script::new("owner", PASSWORD),
    )
    .await
}

async fn create_with_maildrop(
    harness: &Harness,
    owner: &Session,
    smtp_port: Option<u16>,
    script: fake_pop3::Script,
) -> (String, fake_pop3::Seen) {
    allow_loopback(harness, owner).await;
    add_maildrop(harness, owner, smtp_port, script, "owner@example.test").await
}

async fn add_maildrop(
    harness: &Harness,
    owner: &Session,
    smtp_port: Option<u16>,
    script: fake_pop3::Script,
    address: &str,
) -> (String, fake_pop3::Seen) {
    let (port, seen) = fake_pop3::start(script).await;
    let mut config = json!({
        "displayName": "Inbox",
        "emailAddress": address,
        "providerId": null,
        "backend": "pop3",
        "pop3": { "host": "127.0.0.1", "port": port, "tls": "none", "username": "owner" },
        "authentication": {
            "kind": "password", "mode": "pop3",
            "password": { "action": "replace", "value": PASSWORD }
        },
        "route": { "kind": "direct" }
    });
    if let Some(smtp_port) = smtp_port {
        config["smtp"] = json!({
            "host": "127.0.0.1", "port": smtp_port, "tls": "none", "username": "owner"
        });
        config["authentication"]["smtpPassword"] =
            json!({ "action": "replace", "value": PASSWORD });
    }
    let account = harness
        .auth_data(owner.post(
            "/api/v1/accounts",
            json!({ "requestId": Uuid::new_v4(), "config": config }),
        ))
        .await;
    (account["id"].as_str().unwrap().to_owned(), seen)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resident_mailbox_receives_pop3_before_login_and_wakes_reminders_after_logout() {
    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (account_id, seen) = create_pop3_account(&harness, &owner, None).await;
    assert!(harness.data.path().join("mail/vault.enc").is_file());
    let runtime = Arc::downgrade(&harness.runtime());
    let logout = harness
        .auth_data(owner.post("/api/v1/auth/logout", json!({})))
        .await;
    assert_eq!(logout["loggedOut"], true);
    harness.assert_signed_out(Some(&owner)).await;
    wait_for_pop3_round(&seen, 0).await;
    assert!(runtime.ptr_eq(&Arc::downgrade(&harness.runtime())));
    let (data, config) = harness.stop().await;
    assert!(runtime.upgrade().is_none());
    let completed = pop3_rounds(&seen);
    seen.deliver(fake_pop3::TestMessage::new(
        "restart-1",
        "From: sender@example.test\r\nTo: owner@example.test\r\nSubject: After restart\r\nMessage-ID: <restart-1@example.test>\r\n\r\nHello\r\n",
    ));

    let reopened = Harness::open(data, config);
    wait_for_pop3_round(&seen, completed).await;
    assert_eq!(
        seen.commands()
            .iter()
            .filter(|cmd| cmd.starts_with("RETR "))
            .count(),
        1
    );
    wait_for_ready(&reopened.app).await;
    let (browser, _) = reopened.issued_session(login(json!({}))).await;
    assert_eq!(browser.instance_id, owner.instance_id);
    let inbox = reopened
        .auth_data(browser.post(
            "/api/v1/rpc/emails_list",
            json!({ "query": { "accountIds": [account_id], "folderRole": "inbox" } }),
        ))
        .await;
    let items = inbox["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["subject"], "After restart");

    // An HTTP subscriber would need a live session, so observe the resident core.
    let mut events = reopened.runtime().subscribe_sse();
    let wake_at = Utc::now() + chrono::Duration::seconds(5);
    let snooze = reopened
        .auth_data(browser.post(
            "/api/v1/rpc/emails_snooze",
            json!({ "emailIds": [items[0]["id"]], "snoozedUntil": wake_at }),
        ))
        .await;
    assert_eq!(snooze["changedCount"], 1);
    reopened
        .auth_data(browser.post("/api/v1/auth/logout", json!({})))
        .await;
    reopened.assert_signed_out(Some(&browser)).await;
    assert!(
        Utc::now() < wake_at,
        "the last session ended before the reminder"
    );

    let due = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let event = events.recv().await.unwrap();
            if event.event == "mailx://reminders-due" {
                return event.data;
            }
        }
    })
    .await
    .expect("a snoozed message wakes after the last session ends");
    assert_eq!(due["count"], 1);
    assert_eq!(due["items"][0]["emailId"], items[0]["id"]);
    let (next, _) = reopened.issued_session(login(json!({}))).await;
    let reminders = reopened
        .auth_data(next.post("/api/v1/rpc/reminders_list", json!({})))
        .await;
    assert_eq!(reminders["due"], due["items"]);
    assert!(reopened.state.shutdown().await);
}

fn pop3_rounds(seen: &fake_pop3::Seen) -> usize {
    seen.commands().iter().filter(|cmd| *cmd == "QUIT").count()
}

async fn wait_for_pop3_round(seen: &fake_pop3::Seen, completed: usize) {
    tokio::time::timeout(Duration::from_secs(15), async {
        while pop3_rounds(seen) <= completed {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("POP3 worker completes a round");
}

async fn queue_smtp_message(
    harness: &Harness,
    owner: &Session,
    account_id: &str,
    recipient: &str,
) -> Value {
    let draft = harness
        .auth_data(owner.post(
            "/api/v1/drafts",
            json!({
                "accountId": account_id,
                "to": [{ "name": null, "address": recipient }],
                "cc": [], "bcc": [], "subject": "SMTP shutdown", "bodyHtml": "Hello",
                "clientMutationId": Uuid::new_v4(),
            }),
        ))
        .await;
    harness
        .auth_data(owner.post(
            "/api/v1/rpc/outbox_queue_send",
            json!({
                "draftId": draft["id"],
                "expectedRevision": draft["revision"],
                "clientMutationId": Uuid::new_v4(),
            }),
        ))
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_editor_cannot_discard_another_sessions_saved_draft() {
    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (second, _) = harness.issued_session(login(json!({}))).await;
    let (port, _) = fake_smtp::start(fake_smtp::Script::new(fake_smtp::Mode::Plain)).await;
    let (account, _) = create_pop3_account(&harness, &owner, Some(port)).await;
    let draft = harness
        .auth_data(owner.post(
            "/api/v1/drafts",
            json!({
                "accountId": account, "to": [], "cc": [], "bcc": [], "subject": "", "bodyHtml": "",
                "clientMutationId": Uuid::new_v4(),
            }),
        ))
        .await;
    let id = draft["id"].as_str().unwrap();
    let saved = harness
        .auth_data(second.post(
            "/api/v1/rpc/drafts_update",
            json!({"request": {
                "id": id, "expectedRevision": draft["revision"], "to": [], "cc": [], "bcc": [],
                "subject": "Keep me", "bodyHtml": "Saved from another browser",
            }}),
        ))
        .await;
    assert_eq!(saved["revision"], 2);
    let path = format!("/api/v1/drafts/{id}");
    let rpc = "/api/v1/rpc/drafts_delete";
    let invalid = harness
        .send(owner.post(rpc, json!({ "id": id, "expectedRevision": null })))
        .await;
    assert_eq!(body_json(invalid).await["error"]["code"], "validation");
    for request in [
        owner.post(
            rpc,
            json!({ "id": id, "expectedRevision": draft["revision"] }),
        ),
        write(
            "DELETE",
            &format!("{path}?expectedRevision=1"),
            &owner,
            Some(&owner.csrf),
            json!({}),
        ),
    ] {
        let response = harness.send(request).await;
        assert_eq!(body_json(response).await["error"]["code"], "conflict");
        assert_eq!(
            harness.auth_data(support::get(&path, Some(&second))).await,
            saved
        );
    }
    let deleted = harness
        .send(second.post(
            rpc,
            json!({ "id": id, "expectedRevision": saved["revision"] }),
        ))
        .await;
    assert_eq!(body_json(deleted).await["ok"], true);
    let missing = harness.send(support::get(&path, Some(&owner))).await;
    assert_eq!(missing.status(), http::StatusCode::NOT_FOUND);
    assert!(harness.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_while_opening_leaves_due_mail_for_the_next_ready_runtime() {
    let _policy = POLICY.lock().await;
    let mut script = fake_smtp::Script::new(fake_smtp::Mode::Plain);
    script.password = PASSWORD;
    let (port, smtp) = fake_smtp::start(script).await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (account, pop3) = create_pop3_account(&harness, &owner, Some(port)).await;
    harness.runtime().core.begin_shutdown();
    let item = queue_smtp_message(&harness, &owner, &account, "recipient@example.test").await;
    assert_eq!(item["state"], "queued");
    let (data, config) = harness.stop().await;

    let lock = rusqlite::Connection::open(data.path().join(AUTH_DB)).unwrap();
    lock.execute_batch(
        "UPDATE instance SET setup_state = 'registered';
         CREATE TRIGGER fail_start BEFORE UPDATE OF setup_state ON instance
         BEGIN SELECT RAISE(FAIL, 'synthetic startup failure'); END;",
    )
    .unwrap();
    let stopping = Harness::open(data, config);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !matches!(
            stopping.state.startup_status(),
            mailx_core::StartupStatus::Failed {
                can_retry: true,
                ..
            }
        ) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("failed initialization remains retryable");
    assert_eq!(smtp.lock().unwrap().connections, 0);

    // Hold the retry's startup commit until POP3 proves the new core opened.
    // Both retry requests must share that core, with the due mail still paused.
    lock.execute_batch("DROP TRIGGER fail_start; BEGIN IMMEDIATE;")
        .unwrap();
    let completed = pop3_rounds(&pop3);
    let retry = stopping.state.retry_startup();
    assert_eq!(stopping.state.retry_startup(), retry);
    wait_for_pop3_round(&pop3, completed).await;
    assert!(matches!(
        stopping.state.startup_status(),
        mailx_core::StartupStatus::Initializing { .. }
    ));
    stopping.state.begin_shutdown();
    let stopped = stopping.state.retry_startup();
    assert!(matches!(
        stopped,
        mailx_core::StartupStatus::Failed {
            can_retry: false,
            ..
        }
    ));
    for _ in 0..2 {
        assert!(
            tokio::time::timeout(Duration::from_millis(20), stopping.state.shutdown())
                .await
                .is_err(),
            "a cancelled waiter cannot detach the opening task"
        );
    }
    assert_eq!(stopping.state.startup_status(), stopped);
    drop(lock);
    let (data, config) = stopping.stop().await;
    assert_eq!(smtp.lock().unwrap().connections, 0);

    let ready = Harness::open(data, config);
    wait_for_ready(&ready.app).await;
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let current = ready
                .auth_data(owner.post("/api/v1/rpc/outbox_get", json!({ "id": item["id"] })))
                .await;
            if current["state"] == "accepted" {
                assert_eq!(current["attempts"], 1);
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("successful restart resumes queued mail");
    assert!(ready.state.shutdown().await);
    assert_eq!(smtp.lock().unwrap().connections, 1);
    assert!(fake_smtp::saw(&smtp, "BODY-END"));
}

#[test]
fn shutdown_pauses_queued_mail_even_when_the_callers_blocking_pool_is_full() {
    // Keep the caller's only blocking thread occupied. The mailbox executor
    // can still claim and send, so a deferred pause would allow a connection.
    let caller = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    let parked = Arc::new(tokio::sync::Notify::new());
    let idle = parked.clone();
    let mailbox = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .on_thread_park(move || idle.notify_waiters())
        .enable_all()
        .build()
        .unwrap();
    mailbox.block_on(async {
        let _policy = POLICY.lock().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let harness = Harness::new();
        let owner = setup_owner(&harness).await;
        let (account, _) = create_pop3_account(&harness, &owner, Some(port)).await;
        let runtime = harness.runtime();
        runtime.core.begin_shutdown();
        let item = queue_smtp_message(&harness, &owner, &account, "recipient@example.test").await;
        let id = item["id"].as_str().unwrap();
        runtime.core.outbox_send_now(id).unwrap();

        let (entered, busy) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        let blocker = caller.spawn_blocking(move || {
            entered.send(()).unwrap();
            let _ = held.recv_timeout(Duration::from_secs(15));
        });
        busy.await.unwrap();
        // The single-threaded mailbox cannot run the woken worker until we yield.
        runtime.core.cancel_shutdown();
        {
            let _context = caller.enter();
            harness.state.begin_shutdown();
        }
        assert!(harness.state.ready_runtime().is_none());
        assert_eq!(
            harness.send(support::get(READYZ, None)).await.status(),
            http::StatusCode::SERVICE_UNAVAILABLE
        );
        // Give the woken sender both storage turns (admission, then claim)
        // before shutdown() can abort it. At each park the runnable tasks have
        // yielded. A marker on the sole blocking thread follows their DB work.
        tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..2 {
                parked.notified().await;
                tokio::task::spawn_blocking(|| {}).await.unwrap();
            }
        })
        .await
        .expect("mailbox worker settles before teardown");
        let queued = runtime.core.outbox_read(id).unwrap();
        assert_eq!(queued.state, mailx_core::OutboxState::Queued);
        assert_eq!(queued.attempts, 0);
        drop(runtime);
        tokio::select! {
            biased;
            _ = listener.accept() => panic!("SMTP work started after shutdown"),
            result = async { tokio::join!(harness.state.shutdown(), harness.state.shutdown()) } => {
                assert_eq!(result, (true, true));
            }
            _ = tokio::time::sleep(Duration::from_secs(5)) => {
                panic!("shutdown waited for the caller's pool");
            }
        }
        release.send(()).unwrap();
        blocker.await.unwrap();
    });
}

async fn smtp_shutdown_and_restart(stall: Option<fake_smtp::Stage>) -> Value {
    let _policy = POLICY.lock().await;
    const PROBE: &str = "probe@example.test";
    let mut script = fake_smtp::Script::new(fake_smtp::Mode::Plain);
    script.password = PASSWORD;
    script.stall = stall;
    script.reject_rcpt = vec![PROBE];
    let (port, seen) = fake_smtp::start(script).await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (account_id, _) = create_pop3_account(&harness, &owner, Some(port)).await;
    let queued = queue_smtp_message(&harness, &owner, &account_id, "recipient@example.test").await;
    tokio::time::timeout(Duration::from_secs(15), async {
        while !fake_smtp::saw(&seen, "BODY-END") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("SMTP peer receives the complete message");

    let outbox_get =
        |item: &Value| owner.post("/api/v1/rpc/outbox_get", json!({ "id": item["id"] }));
    if stall.is_some() {
        let sending = harness.auth_data(outbox_get(&queued)).await;
        assert_eq!(sending["state"], "sending");
        assert_eq!(sending["attempts"], 1);
        assert!(sending["dataStartedAt"].is_string());
    }
    let started = std::time::Instant::now();
    harness.state.begin_shutdown();
    let drained = tokio::time::timeout(Duration::from_secs(6), harness.state.shutdown())
        .await
        .expect("mailbox settles within the server's shutdown deadline");
    assert_eq!(drained, stall.is_none());
    assert_eq!(harness.state.shutdown().await, drained);
    if stall.is_some() {
        assert!(
            started.elapsed() >= Duration::from_secs(5),
            "in-flight SMTP gets the full drain period"
        );
    }
    let (data, config) = harness.into_parts();
    let reopened = Harness::open(data, config);
    wait_for_ready(&reopened.app).await;

    // Exercise the restarted account's send worker. Rejecting the probe at RCPT
    // keeps the original message the only one that can reach DATA.
    let probe = queue_smtp_message(&reopened, &owner, &account_id, PROBE).await;
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let item = reopened.auth_data(outbox_get(&probe)).await;
            if item["state"] == "failed" {
                assert_eq!(item["error"]["reason"], "recipientsRejected");
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("restarted worker processes the next message");
    let recovered = reopened.auth_data(outbox_get(&queued)).await;
    assert_eq!(recovered["id"], queued["id"]);
    assert!(queued["messageId"].is_string());
    assert_eq!(recovered["messageId"], queued["messageId"]);
    assert_eq!(recovered["attempts"], 1);
    assert_eq!(recovered.get("nextAttemptAt"), Some(&Value::Null));
    assert!(reopened.state.shutdown().await);
    assert_eq!(seen.lock().unwrap().connections, 2);
    assert_eq!(
        fake_smtp::commands(&seen)
            .iter()
            .filter(|cmd| *cmd == "BODY-END")
            .count(),
        1
    );
    recovered
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn smtp_shutdown_timeout_recovers_unknown_without_resending() {
    let item = smtp_shutdown_and_restart(Some(fake_smtp::Stage::Final)).await;
    assert_eq!(item["state"], "unknown");
    assert_eq!(item["error"]["reason"], "interrupted");
    assert!(item["acceptedAt"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn smtp_clean_shutdown_preserves_acceptance_without_resending() {
    let item = smtp_shutdown_and_restart(None).await;
    assert_eq!(item["state"], "accepted");
    assert_eq!(item["serverReply"]["code"], 250);
    assert!(item["acceptedAt"].is_string());
}

#[tokio::test]
async fn network_tightening_blocks_new_connections_but_preserves_live_streams() {
    use mailx_core::connect_outbound_tcp;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    assert!(connect_outbound_tcp("127.0.0.1", port).await.is_err());
    allow_loopback(&harness, &owner).await;
    let mut client = connect_outbound_tcp("127.0.0.1", port).await.unwrap();
    let (mut peer, _) = listener.accept().await.unwrap();
    let updated = harness.auth_data(owner.post("/api/v1/rpc/instance_update_network", json!({
        "revision":1, "allowPrivateOutbound":false, "allowedPrivateHosts":[], "allowCustomProxies":false
    }))).await;
    assert_eq!(updated["revision"], 2);
    assert!(connect_outbound_tcp("127.0.0.1", port).await.is_err());
    client.write_u8(17).await.unwrap();
    assert_eq!(peer.read_u8().await.unwrap(), 17);
    assert!(harness.state.shutdown().await);
}

const GET_SETTINGS: &str = "/api/v1/rpc/instance_get_settings";
const BEGIN: &str = "/api/v1/rpc/instance_begin_oidc";
const CONFIRM: &str = "/api/v1/rpc/instance_confirm_oidc";
const OIDC_SUB: &str = " Owner|Id ";

struct Provider {
    issuer: String,
    key: Arc<Ed25519KeyPair>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl Provider {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let issuer = format!("http://{}/tenant/", listener.local_addr().unwrap());
        let discovery = json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}authorize"),
            "token_endpoint": format!("{issuer}token"),
            "jwks_uri": format!("{issuer}jwks"),
            "introspection_endpoint": format!("{issuer}introspect"),
            "introspection_endpoint_auth_methods_supported": ["client_secret_post"],
            "token_endpoint_auth_methods_supported": ["client_secret_post", "none"],
        });
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let key = Arc::new(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap());
        let jwks = json!({ "keys": [{
            "kty": "OKP", "crv": "Ed25519", "kid":"test", "x": URL_SAFE_NO_PAD.encode(key.public_key().as_ref())
        }] });
        let origin = issuer.clone();
        let source = issuer.clone();
        let signing = Arc::clone(&key);
        let app = Router::new()
            .route(
                "/tenant/.well-known/openid-configuration",
                get(move || async move { Json(discovery) }),
            )
            .route("/tenant/jwks", get(move || async move { Json(jwks) }))
            .route(
                "/tenant/introspect",
                post(move |body: String| {
                    let mut claims = tool_claims(&source);
                    async move {
                        let params = url::form_urlencoded::parse(body.as_bytes())
                            .into_owned()
                            .collect::<std::collections::HashMap<_, _>>();
                        assert_eq!(params["client_id"], "resource");
                        assert_eq!(params["client_secret"], PASSWORD);
                        assert_eq!(params["token_type_hint"], "access_token");
                        if params["token"] == "offline" {
                            return (http::StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null));
                        }
                        claims["active"] = json!(params["token"] != "inactive");
                        if params["token"] == "ahead" {
                            claims["nbf"] = json!(Utc::now().timestamp() + 30);
                        }
                        claims["token_type"] = json!("Bearer");
                        (http::StatusCode::OK, Json(claims))
                    }
                }),
            )
            .route(
                "/tenant/token",
                post(move |body: String| {
                    let key = Arc::clone(&signing);
                    let mut issuer = origin.clone();
                    async move {
                        let params = url::form_urlencoded::parse(body.as_bytes())
                            .into_owned()
                            .collect::<std::collections::HashMap<_, _>>();
                        assert_eq!(params["client_id"], "web");
                        assert_eq!(params["grant_type"], "authorization_code");
                        let mut parts = params["code"].split('.');
                        let scenario = parts.next().unwrap();
                        let nonce = parts.next().unwrap();
                        let challenge = parts.next().unwrap();
                        assert_eq!(
                            challenge,
                            mailx_server::auth::oidc::pkce_s256_challenge(&params["code_verifier"])
                        );
                        if scenario == "issuer" {
                            issuer.pop();
                        }
                        let now = Utc::now().timestamp();
                        let mut claims = json!({
                            "iss": issuer, "sub": OIDC_SUB, "aud": "web", "nonce": nonce,
                            "iat": now, "exp": now + 300, "email":"owner@example.test",
                        });
                        match scenario {
                            "other" => claims["sub"] = json!("Owner|Id"),
                            "expired" => claims["exp"] = json!(now - 90),
                            "nonce" => claims["nonce"] = json!("wrong"),
                            "audience" => claims["aud"] = json!("other"),
                            "authorized" => claims["azp"] = json!("other"),
                            "multiple" => claims["aud"] = json!(["web", "other"]),
                            "future" => claims["nbf"] = json!(now + 500),
                            "secret" => assert_eq!(
                                params.get("client_secret").map(String::as_str),
                                Some(PASSWORD)
                            ),
                            "public" => assert!(!params.contains_key("client_secret")),
                            _ => (),
                        }
                        let mut token = sign(&key, "JWT", &claims);
                        if scenario == "invalid" {
                            token.pop();
                        }
                        Json(json!({ "id_token": token }))
                    }
                }),
            );
        let handle = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            issuer,
            key,
            handle,
        }
    }

    fn configuration(&self, revision: u32, secret: Value) -> Value {
        json!({ "revision": revision, "config": { "issuer": self.issuer, "clientId":"web", "providerName":"Example",
            "scopes":"openid profile email", "clientSecret":secret }, "proof":{ "password":PASSWORD } })
    }
}

struct Attempt {
    cookie: String,
    state: String,
    nonce: String,
    challenge: String,
}

impl Attempt {
    async fn start(harness: &Harness, request: http::Request<axum::body::Body>) -> Self {
        let binding = request.uri().path() == BEGIN;
        let response = harness.send(request).await;
        assert_eq!(response.status(), if binding { 200 } else { 302 });
        let cookie = response.headers()[http::header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let target = if binding {
            body_json(response).await["data"]["authorizationUrl"]
                .as_str()
                .unwrap()
                .to_owned()
        } else {
            response.headers()[http::header::LOCATION]
                .to_str()
                .unwrap()
                .to_owned()
        };
        let url = url::Url::parse(&target).unwrap();
        let params = url
            .query_pairs()
            .into_owned()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(
            params["redirect_uri"],
            format!("{PUBLIC_ORIGIN}/api/v1/auth/oidc/callback")
        );
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["response_type"], "code");
        Self {
            cookie,
            state: params["state"].clone(),
            nonce: params["nonce"].clone(),
            challenge: params["code_challenge"].clone(),
        }
    }

    async fn callback(
        &self,
        harness: &Harness,
        session: Option<&Session>,
        scenario: &str,
    ) -> axum::response::Response {
        let uri = format!(
            "/api/v1/auth/oidc/callback?code={scenario}.{}.{}&state={}",
            self.nonce, self.challenge, self.state
        );
        let mut request = support::get(&uri, session);
        request
            .headers_mut()
            .append(http::header::COOKIE, self.cookie.parse().unwrap());
        let response = harness.send(request).await;
        assert_eq!(response.status(), 302);
        response
    }
}

async fn start_oidc_harness() -> (Harness, Session) {
    let (data, config) = Harness::new().stop().await;
    seed_origin(&config, PUBLIC_ORIGIN);
    let harness = Harness::open(data, config);
    let owner = setup_owner(&harness).await;
    allow_loopback(&harness, &owner).await;
    (harness, owner)
}

fn sign(key: &Ed25519KeyPair, typ: &str, claims: &Value) -> String {
    let header = json!({ "alg":"EdDSA", "kid":"test", "typ":typ });
    let header = URL_SAFE_NO_PAD.encode(header.to_string());
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    let input = format!("{header}.{payload}");
    let signature = URL_SAFE_NO_PAD.encode(key.sign(input.as_bytes()).as_ref());
    format!("{input}.{signature}")
}

fn tool_claims(issuer: &str) -> Value {
    let now = Utc::now().timestamp();
    json!({"iss":issuer, "sub":OIDC_SUB, "aud":format!("{PUBLIC_ORIGIN}/mcp"),
           "iat":now, "exp":now + 60, "scope":"openid mcp:tools"})
}

#[tokio::test]
async fn external_mcp_checks_access_tokens_independently_of_web_login() {
    let _policy = POLICY.lock().await;
    let provider = Provider::start().await;
    let (harness, owner) = start_oidc_harness().await;
    let config = provider.configuration(1, json!({"action":"clear"}));
    let attempt = Attempt::start(&harness, owner.post(BEGIN, config)).await;
    attempt.callback(&harness, Some(&owner), "public").await;
    let view = harness.auth_data(owner.post(GET_SETTINGS, json!({}))).await;
    let confirm = json!({"revision":1, "id":view["pendingOidc"]["id"]});
    let bound = harness.auth_data(owner.post(CONFIRM, confirm)).await;
    let update = owner.post(
        "/api/v1/rpc/instance_update_mcp",
        json!({
            "revision": bound["revision"],
            "remoteMcp": {
                "mode":"external_oidc", "introspectionClientId":"resource",
                "introspectionSecret":{"action":"replace", "value":PASSWORD}
            }
        }),
    );
    let saved = harness.auth_data(update).await;
    assert!(!saved.to_string().contains(PASSWORD));
    let discovery = harness
        .send(support::get(
            "/.well-known/oauth-protected-resource/mcp",
            None,
        ))
        .await;
    assert_eq!(
        body_json(discovery).await["authorization_servers"],
        json!([provider.issuer])
    );
    let list = |token: &str| {
        let mut request = post_json(
            "/mcp",
            json!({"jsonrpc":"2.0", "id":1, "method":"tools/list"}),
        );
        request.headers_mut().insert(
            http::header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        request
    };
    let claims = tool_claims(&provider.issuer);
    let signed = sign(&provider.key, "at+jwt", &claims);
    assert_eq!(harness.send(list(&signed)).await.status(), 403);
    harness
        .auth_data(owner.post("/api/v1/rpc/mcp_set_enabled", json!({"enabled":true})))
        .await;
    for (token, status) in [
        (signed.as_str(), 200),
        ("opaque", 200),
        ("ahead", 200),
        ("ewAB.provider.ticket", 200),
        ("opaque.provider.ticket", 200),
        ("inactive", 401),
        ("mxoat_opaque", 401),
    ] {
        assert_eq!(harness.send(list(token)).await.status(), status);
    }
    let offline = harness.send(list("offline")).await;
    assert_eq!(offline.status(), http::StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(offline.headers()[http::header::CACHE_CONTROL], "no-store");
    assert_eq!(body_json(offline).await["error"]["code"], "unavailable");
    let mut ahead = claims.clone();
    ahead["iat"] = json!(Utc::now().timestamp() + 30);
    let token = sign(&provider.key, "at+jwt", &ahead);
    assert_eq!(harness.send(list(&token)).await.status(), 200);
    let identity = sign(&provider.key, "JWT", &claims);
    assert_eq!(harness.send(list(&identity)).await.status(), 401);
    // The introspection fixture accepts any other token. A damaged signed
    // token must still be denied locally, never retried as an opaque token.
    let (input, _) = signed.rsplit_once('.').unwrap();
    assert_eq!(
        harness
            .send(list(&format!("{input}.invalid")))
            .await
            .status(),
        401
    );
    for (field, value, status) in [
        ("iss", json!(provider.issuer.trim_end_matches('/')), 401),
        ("sub", json!(OIDC_SUB.trim()), 401),
        ("aud", json!(PUBLIC_ORIGIN), 401),
        ("exp", json!(Utc::now().timestamp()), 401),
        ("token_use", json!("id"), 401),
        ("scope", json!("mcp:tools:read"), 403),
        ("scope", Value::Null, 403),
    ] {
        let mut invalid = claims.clone();
        invalid[field] = value;
        let token = sign(&provider.key, "at+jwt", &invalid);
        assert_eq!(harness.send(list(&token)).await.status(), status, "{field}");
    }
    assert!(harness.state.shutdown().await);
}

#[tokio::test]
async fn online_owner_reset_suspends_oidc_and_external_mcp_until_reconfirmed() {
    let _policy = POLICY.lock().await;
    let provider = Provider::start().await;
    let (harness, owner) = start_oidc_harness().await;
    let config = provider.configuration(1, json!({"action":"replace","value":PASSWORD}));
    let attempt = Attempt::start(&harness, owner.post(BEGIN, config)).await;
    attempt.callback(&harness, Some(&owner), "secret").await;
    let view = harness.auth_data(owner.post(GET_SETTINGS, json!({}))).await;
    let confirm = json!({"revision":1, "id":view["pendingOidc"]["id"]});
    harness.auth_data(owner.post(CONFIRM, confirm)).await;
    let enable = |owner: &Session, revision| {
        owner.post(
            "/api/v1/rpc/instance_update_mcp",
            json!({"revision": revision, "remoteMcp":{
                "mode":"external_oidc", "introspectionClientId":"resource",
                "introspectionSecret":{"action":"replace","value":PASSWORD}
            }}),
        )
    };
    harness.auth_data(enable(&owner, 2)).await;
    harness
        .auth_data(owner.post("/api/v1/rpc/mcp_set_enabled", json!({"enabled":true})))
        .await;
    let signed = sign(&provider.key, "at+jwt", &tool_claims(&provider.issuer));
    let mut request = support::get("/mcp", None);
    request.headers_mut().insert(
        http::header::AUTHORIZATION,
        format!("Bearer {signed}").parse().unwrap(),
    );
    let stream = harness.send(request).await;
    assert_eq!(stream.status(), 200);
    let body = axum::body::to_bytes(stream.into_body(), 4096);
    tokio::pin!(body);
    assert!(
        tokio::time::timeout(Duration::from_millis(30), &mut body)
            .await
            .is_err()
    );
    let login_path = "/api/v1/auth/oidc/login";
    let _pending_login = Attempt::start(&harness, support::get(login_path, None)).await;
    let pending = provider.configuration(3, json!({"action":"keep"}));
    let _pending_bind = Attempt::start(&harness, owner.post(BEGIN, pending)).await;
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_mailx-server"))
        .env_clear()
        .env("MAILX_MASTER_KEY", "ab".repeat(32))
        .env("TEMP", std::env::temp_dir())
        .env("TMP", std::env::temp_dir())
        .args(["reset-owner", "--data-dir"])
        .arg(harness.data.path())
        .args(["--email", "new@example.test"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let output = String::from_utf8(output.stdout).unwrap();
    let temporary = output
        .lines()
        .find_map(|s| s.strip_prefix("Temporary Password: "))
        .unwrap();
    let mut codes = output.lines().filter_map(|s| s.trim().strip_prefix("- "));
    let count: i64 = rusqlite::Connection::open(harness.data.path().join(AUTH_DB))
        .unwrap()
        .query_row("SELECT COUNT(*) FROM oidc_tx_states", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
    // With no new HTTP request, a live stream must notice the CLI write itself.
    tokio::time::timeout(Duration::from_secs(14), body)
        .await
        .expect("external MCP stream stayed open after reset")
        .unwrap();
    assert_eq!(harness.send(support::get("/mcp", None)).await.status(), 404);
    assert_eq!(
        harness.send(support::get(login_path, None)).await.status(),
        404
    );
    let anonymous = harness
        .auth_data(support::get("/api/v1/auth/session", Some(&owner)))
        .await;
    assert_eq!(anonymous["authenticated"], false);
    assert_eq!(anonymous["oidcEnabled"], false);
    assert_eq!(harness.send(support::get(READYZ, None)).await.status(), 200);
    let login = post_json(
        LOGIN,
        json!({"email":"new@example.test","password":temporary,"totpCode":codes.next().unwrap()}),
    );
    let (new_owner, _) = harness.issued_session(login).await;
    assert_eq!(harness.send(enable(&new_owner, 3)).await.status(), 409);
    let (data, config) = harness.stop().await;
    let harness = Harness::open(data, config);
    wait_for_ready(&harness.app).await;
    let view = harness
        .auth_data(new_owner.post(GET_SETTINGS, json!({})))
        .await;
    assert_eq!(view["oidc"]["verified"], false);
    assert_eq!(view["oidc"]["clientSecretSet"], true);
    assert_eq!(view["remoteMcp"], json!({"mode":"disabled"}));
    assert!(view["pendingOidc"].is_null());
    assert_eq!(view["revision"], 4);
    let mut bind = provider.configuration(4, json!({"action":"keep"}));
    bind["proof"] = json!({"password":temporary,"totpCode":codes.next().unwrap()});
    let attempt = Attempt::start(&harness, new_owner.post(BEGIN, bind)).await;
    attempt.callback(&harness, Some(&new_owner), "secret").await;
    let view = harness
        .auth_data(new_owner.post(GET_SETTINGS, json!({})))
        .await;
    let confirm = json!({"revision":4, "id":view["pendingOidc"]["id"]});
    let bound = harness.auth_data(new_owner.post(CONFIRM, confirm)).await;
    assert_eq!(bound["oidc"]["verified"], true);
    assert_eq!(bound["remoteMcp"]["mode"], "disabled");
    harness.auth_data(enable(&new_owner, 5)).await;
    assert_eq!(harness.send(support::get("/mcp", None)).await.status(), 401);
    assert!(harness.state.shutdown().await);
}

#[tokio::test]
async fn web_callback_preserves_the_subject_and_checks_the_exact_issuer() {
    use http::header::LOCATION;
    let _policy = POLICY.lock().await;
    let provider = Provider::start().await;
    let (harness, owner) = start_oidc_harness().await;
    let (other, _) = harness.issued_session(login(json!({}))).await;
    let config = provider.configuration(1, json!({"action":"replace","value":PASSWORD}));
    let attempt = Attempt::start(&harness, owner.post(BEGIN, config)).await;
    let verified = attempt.callback(&harness, Some(&owner), "secret").await;
    assert_eq!(verified.headers()[LOCATION], "/#oidc-binding");
    let view = harness.auth_data(owner.post(GET_SETTINGS, json!({}))).await;
    assert!(view["oidc"].is_null());
    assert_eq!(view["pendingOidc"]["subject"], OIDC_SUB);
    assert!(!view.to_string().contains(PASSWORD));
    let confirm = json!({"revision":1, "id":view["pendingOidc"]["id"]});
    assert!(harness.auth_data(other.post(GET_SETTINGS, json!({}))).await["pendingOidc"].is_null());
    assert_eq!(
        harness
            .send(other.post(CONFIRM, confirm.clone()))
            .await
            .status(),
        409
    );
    let bound = harness.auth_data(owner.post(CONFIRM, confirm)).await;
    assert_eq!(bound["oidc"]["issuer"], provider.issuer);
    assert_eq!(bound["oidc"]["clientSecretSet"], true);
    assert_eq!(bound["revision"], 2);
    assert_eq!(
        attempt
            .callback(&harness, Some(&owner), "secret")
            .await
            .headers()[LOCATION],
        "/#oidc-binding-failed"
    );
    let unfinished = Attempt::start(
        &harness,
        owner.post(BEGIN, provider.configuration(2, json!({"action":"keep"}))),
    )
    .await;
    let (data, config) = harness.stop().await;
    let harness = Harness::open(data, config);
    wait_for_ready(&harness.app).await;
    let failed = unfinished.callback(&harness, Some(&owner), "secret").await;
    assert_eq!(failed.headers()[LOCATION], "/#oidc-binding-failed");
    assert!(harness.auth_data(owner.post(GET_SETTINGS, json!({}))).await["pendingOidc"].is_null());
    let history = || {
        harness.auth_data(support::get(
            "/api/v1/auth/login-history?method=oidc",
            Some(&owner),
        ))
    };
    assert_eq!(history().await["failedLastWeek"], 0);
    let mut failed_attempts = 0;
    for scenario in [
        "other",
        "issuer",
        "expired",
        "nonce",
        "audience",
        "authorized",
        "multiple",
        "future",
        "invalid",
        "secret",
    ] {
        let flow = Attempt::start(
            &harness,
            support::get("/api/v1/auth/oidc/login?return_to=%2Finbox", None),
        )
        .await;
        let result = flow.callback(&harness, None, scenario).await;
        if scenario != "secret" {
            failed_attempts += 1;
        }
        assert_eq!(
            history().await["failedLastWeek"],
            failed_attempts,
            "{scenario}"
        );
        if scenario == "secret" {
            assert_eq!(result.headers()[LOCATION], "/inbox");
            let mut get = support::get("/api/v1/auth/session", None);
            get.headers_mut().insert(
                http::header::COOKIE,
                session_cookie(&result)
                    .split(';')
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap(),
            );
            let signed_in = harness.auth_data(get).await;
            assert_eq!(signed_in["loginMethod"], "oidc");
            assert_eq!(session_instance_id(&signed_in), owner.instance_id);
        } else {
            assert!(
                result.headers()[LOCATION]
                    .to_str()
                    .unwrap()
                    .starts_with("/?auth_error="),
                "{scenario}"
            );
            assert_eq!(
                result
                    .headers()
                    .get_all(http::header::SET_COOKIE)
                    .iter()
                    .count(),
                1
            );
        }
    }
    assert!(harness.state.shutdown().await);
}

#[tokio::test]
async fn candidate_errors_preserve_the_previous_client_and_local_recovery() {
    use http::header::LOCATION;
    let _policy = POLICY.lock().await;
    let provider = Provider::start().await;
    let (harness, owner) = start_oidc_harness().await;
    let config = |revision, action| provider.configuration(revision, action);
    let begin = |input| Attempt::start(&harness, owner.post(BEGIN, input));
    let old = begin(config(1, json!({"action":"replace","value":PASSWORD}))).await;
    old.callback(&harness, Some(&owner), "secret").await;
    let confirm = || async {
        let view = harness.auth_data(owner.post(GET_SETTINGS, json!({}))).await;
        assert_eq!(view["pendingOidc"]["subject"], OIDC_SUB);
        owner.post(
            CONFIRM,
            json!({"revision": view["revision"], "id": view["pendingOidc"]["id"]}),
        )
    };
    let saved = harness.auth_data(confirm().await).await;
    let db = rusqlite::Connection::open(harness.data.path().join(AUTH_DB)).unwrap();
    let read = || {
        db.query_row(
            "SELECT config_json, encrypted_secrets FROM instance_settings",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<Vec<u8>>>(1)?)),
        )
        .unwrap()
    };
    let persisted = read();
    assert!(!persisted.0.contains(PASSWORD));
    assert!(!String::from_utf8_lossy(persisted.1.as_ref().unwrap()).contains(PASSWORD));
    let keep = config(2, json!({"action":"keep"}));
    let mut changed = keep.clone();
    changed["config"]["clientId"] = json!("changed");
    assert_eq!(harness.send(owner.post(BEGIN, changed)).await.status(), 400);
    let next = begin(keep).await;
    assert_eq!(
        next.callback(&harness, Some(&owner), "secret")
            .await
            .headers()[LOCATION],
        "/#oidc-binding"
    );
    db.execute_batch("CREATE TRIGGER reject_binding BEFORE INSERT ON audit_log WHEN NEW.action = 'oidc_bound' BEGIN SELECT RAISE(ABORT, 'fixture'); END;").unwrap();
    assert_eq!(harness.send(confirm().await).await.status(), 500);
    assert_eq!(read(), persisted);
    db.execute_batch("DROP TRIGGER reject_binding").unwrap();
    let view = harness.auth_data(owner.post(GET_SETTINGS, json!({}))).await;
    let cancelled = harness
        .auth_data(owner.post(
            "/api/v1/rpc/instance_cancel_oidc",
            json!({"revision":2, "id":view["pendingOidc"]["id"]}),
        ))
        .await;
    assert_eq!(cancelled["oidc"], saved["oidc"]);
    assert!(cancelled["pendingOidc"].is_null());
    let clear = begin(config(2, json!({"action":"clear"}))).await;
    clear.callback(&harness, Some(&owner), "public").await;
    let saved = harness.auth_data(confirm().await).await;
    assert_eq!(saved["oidc"]["clientSecretSet"], false);
    assert!(read().1.is_none());
    let remove = json!({"revision":3, "proof":{"password":PASSWORD}});
    let view = harness
        .auth_data(owner.post("/api/v1/rpc/instance_unbind_oidc", remove))
        .await;
    assert!(view["oidc"].is_null());
    assert_eq!(view["revision"], 4);
    assert_eq!(
        harness
            .send(support::get("/api/v1/auth/oidc/login", None))
            .await
            .status(),
        404
    );
    assert!(harness.state.shutdown().await);
}
