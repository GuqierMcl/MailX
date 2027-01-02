//! HTTP boundary tests: real routers, real `AppState`, temporary data directories.
//!
//! Cover session-bound writes, shared state across browsers, isolation between
//! instances, and access to the body origin and Remote MCP.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::response::Response;
use chrono::Utc;
use http::Request;
use http::StatusCode;
use http::header;
use http_body_util::BodyExt;
use mailx_core::StartupStatus;
use mailx_server::config::ServerConfig;
use mailx_server::state::AppState;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use uuid::Uuid;

mod support;
use support::*;
const OIDC_ISSUER: &str = "http://127.0.0.1:1";
const SETUP_PREPARE: &str = "/api/v1/auth/local/setup/prepare";
const ENABLE_PREPARE: &str = "/api/v1/auth/totp/enable/prepare";
const ENABLE_COMPLETE: &str = "/api/v1/auth/totp/enable/complete";
const DISABLE: &str = "/api/v1/auth/totp/disable";
const REGENERATE: &str = "/api/v1/auth/totp/recovery-codes/regenerate";
const REVOKE_OTHERS: &str = "/api/v1/auth/sessions/revoke-others";
const STARTUP: &str = "/api/v1/startup";
const RETRY: &str = "/api/v1/startup/retry";
const RPC_STATUS: &str = "/api/v1/rpc/app_get_startup_status";
const RPC_RETRY: &str = "/api/v1/rpc/app_retry_startup";
const GET_SETTINGS: &str = "/api/v1/rpc/instance_get_settings";
const SAVE_SETTINGS: &str = "/api/v1/rpc/instance_update_settings";
const MCP_TOKENS: &str = "/api/v1/auth/mcp-tokens";

fn mail_database(root: &Path, id: Uuid) -> PathBuf {
    root.join("mail").join(mailx_core::bound_database_name(id))
}

fn at_origin(mut request: Request<Body>, origin: &str) -> Request<Body> {
    let authority = origin.split_once("://").unwrap().1;
    let headers = request.headers_mut();
    headers.insert(header::HOST, authority.parse().unwrap());
    headers.insert(header::ORIGIN, origin.parse().unwrap());
    if origin.starts_with("https://") {
        headers.insert("x-forwarded-proto", "https".parse().unwrap());
        request.extensions_mut().insert(axum::extract::ConnectInfo(
            "127.0.0.1:4567".parse::<std::net::SocketAddr>().unwrap(),
        ));
    }
    request
}

fn seed_builtin_mcp(config: &ServerConfig) {
    seed_origin(config, PUBLIC_ORIGIN);
    rusqlite::Connection::open(config.data_dir.join(AUTH_DB)).unwrap()
        .execute("UPDATE instance_settings SET config_json = json_set(config_json, '$.remoteMcp', json_object('mode', 'builtin', 'dcrAllowedHosts', null))", []).unwrap();
}

impl Harness {
    fn with_oidc_provider() -> Self {
        Self::configured_with(&[], |config| seed_origin(config, PUBLIC_ORIGIN))
    }

    async fn with_bound_owner() -> (Self, Session) {
        let instance = Self::with_oidc_provider();
        let owner = setup_owner(&instance).await;
        (instance.bind_oidc().await, owner)
    }

    async fn bind_oidc(self) -> Self {
        let (data, config) = self.stop().await;
        // The binding is read when the instance opens.
        rusqlite::Connection::open(data.path().join(AUTH_DB))
            .unwrap()
            .execute(
                "INSERT INTO oidc_binding(id, issuer, subject,client_id,provider_name,scopes) VALUES (1, ?1, ?2,'mailx-web','OIDC','openid')",
                [OIDC_ISSUER, "owner-subject"],
            )
            .expect("bind the registered local owner");
        let reopened = Self::open(data, config);
        wait_for_ready(&reopened.app).await;
        reopened
    }

    async fn oidc_browser(&self, login_options: Value) -> (Session, Value) {
        let (browser, original) = self.issued_session(login(login_options)).await;
        // Model the persisted result of the provider callback for this browser only.
        let changed = rusqlite::Connection::open(self.data.path().join(AUTH_DB))
            .unwrap()
            .execute(
                "UPDATE sessions SET login_method = 'oidc' WHERE session_hash = ?1",
                [mailx_server::auth::sha256_hex(&browser.cookie)],
            )
            .unwrap();
        assert_eq!(changed, 1);
        let signed_in = self
            .auth_data(get("/api/v1/auth/session", Some(&browser)))
            .await;
        assert_eq!(session_instance_id(&signed_in), browser.instance_id);
        assert_eq!(signed_in["loginMethod"], "oidc");
        assert_eq!(signed_in["owner"], original["owner"]);
        (browser, signed_in)
    }

    fn with_updater(updater: Arc<mailx_server::updater::Updater>) -> Self {
        let data = instance_dir();
        let data_dir = data.path().to_string_lossy().into_owned();
        let config = ServerConfig::from_lookup(|key| {
            let value = match key {
                "MAILX_DATA_DIR" => data_dir.clone(),
                "MAILX_MASTER_KEY" => "ab".repeat(32),
                "MAILX_BODY_ORIGIN" => BODY_ORIGIN.to_owned(),
                _ => return None,
            };
            Some(value)
        })
        .expect("test configuration is valid");
        let state = AppState::with_updater(config, updater).expect("app state opens");
        let app = mailx_server::api::router(Arc::clone(&state));
        Self { state, app, data }
    }
}

impl Harness {
    async fn assert_auth_error(&self, request: Request<Body>, status: StatusCode, code: &str) {
        let path = request.uri().path().to_owned();
        let response = self.send(request).await;
        assert_eq!(response.status(), status, "{path} should return {code}");
        assert_eq!(error_code(&body_json(response).await), code, "{path}");
    }

    async fn assert_unauthorized(&self, request: Request<Body>, code: &str) {
        self.assert_auth_error(request, StatusCode::UNAUTHORIZED, code)
            .await;
    }

    fn set_session_expiry(&self, session: &Session, deadline: i64) {
        let changed = rusqlite::Connection::open(self.data.path().join(AUTH_DB))
            .unwrap()
            .execute(
                "UPDATE sessions SET expires_at = ?1 WHERE session_hash = ?2",
                rusqlite::params![deadline, mailx_server::auth::sha256_hex(&session.cookie)],
            )
            .unwrap();
        assert_eq!(changed, 1);
    }

    async fn open_events(&self, session: &Session, last_event: Option<&str>) -> Body {
        let mut request = get("/api/v1/events", Some(session));
        if let Some(id) = last_event {
            request
                .headers_mut()
                .insert("last-event-id", id.parse().unwrap());
        }
        let response = self.send(request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let mut events = response.into_body();
        let ready = events.frame().await.unwrap().unwrap().into_data().unwrap();
        let ready = std::str::from_utf8(&ready).unwrap();
        assert!(ready.contains("event: ready"));
        assert!(ready.contains(&json!({ "reconnected": last_event.is_some() }).to_string()));
        events
    }

    async fn assert_startup_snapshot(&self, session: &Session) -> Value {
        let snapshot = serde_json::to_value(self.state.startup_status()).unwrap();
        let rest = self.auth_data(get(STARTUP, Some(session))).await;
        let rpc = self.auth_data(session.post(RPC_STATUS, json!({}))).await;
        assert_eq!(rest, snapshot);
        assert_eq!(rpc, snapshot);
        snapshot
    }

    async fn assert_unready(&self, unavailable: &str) {
        let health = self.send(get("/api/v1/healthz", None)).await;
        assert_eq!(health.status(), StatusCode::OK);
        let ready = self.send(get(READYZ, None)).await;
        assert_eq!(
            ready.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "readiness while {unavailable} is unavailable"
        );
        assert_eq!(
            body_json(ready).await,
            json!({ "ok": false, "status": "unready" })
        );
    }

    async fn assert_mailbox_unavailable(&self, session: &Session) {
        assert!(self.state.ready_runtime().is_none());
        self.assert_unready("mailbox").await;
        for request in [
            get("/api/v1/accounts", Some(session)),
            get("/api/v1/events", Some(session)),
            session.post("/api/v1/rpc/accounts_list", json!({})),
        ] {
            let response = self.send(request).await;
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(error_code(&body_json(response).await), "coreNotReady");
        }
    }

    async fn wait_for_mailbox_failure(&self, session: &Session) -> Value {
        tokio::time::timeout(Duration::from_secs(15), async {
            while matches!(
                self.state.startup_status(),
                StartupStatus::Initializing { .. }
            ) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("mailbox startup finishes");
        let failed = self.assert_startup_snapshot(session).await;
        assert_eq!(failed["state"], "failed");
        assert_eq!(failed["canRetry"], true);
        assert!(failed["error"]["code"].is_string());
        self.assert_mailbox_unavailable(session).await;
        failed
    }

    async fn assert_retry_rejected(&self, session: &Session) {
        let mail = self.data.path().join("mail");
        let before = instance_snapshot(&mail);
        let previous = self.assert_startup_snapshot(session).await;
        self.auth_data(session.post(RETRY, json!({}))).await;
        let failed = self.wait_for_mailbox_failure(session).await;
        assert!(failed["revision"].as_u64().unwrap() > previous["revision"].as_u64().unwrap());
        assert_eq!(instance_snapshot(&mail), before);
    }

    async fn assert_rotation(&self, previous: &Session, sibling: &Session, current: &Session) {
        assert_eq!(current.instance_id, previous.instance_id);
        assert!(current.cookie != previous.cookie);
        assert!(!current.csrf.is_empty() && current.csrf != previous.csrf);
        self.assert_signed_out(Some(previous)).await;
        self.assert_signed_out(Some(sibling)).await;
        let stale = write(
            "POST",
            REVOKE_OTHERS,
            current,
            Some(&previous.csrf),
            json!({ "password": PASSWORD }),
        );
        self.assert_auth_error(stale, StatusCode::FORBIDDEN, "csrf_invalid")
            .await;
    }
}

async fn setup_with_totp(harness: &Harness) -> (Session, Value, String) {
    let prepared = harness.auth_data(local_setup_request(SETUP_PREPARE)).await;
    let complete = json!({
        "prepareToken": prepared["prepareToken"],
        "totpCode": enrollment_code(&prepared),
    });
    let (session, setup) = harness
        .issued_session(post_json(SETUP_COMPLETE, complete))
        .await;
    assert_eq!(setup["session"]["owner"]["email"], "owner@example.test");
    assert_eq!(setup["session"]["owner"]["displayName"], "Owner");
    wait_for_ready(&harness.app).await;
    (
        session,
        setup,
        prepared["totpSecret"].as_str().unwrap().to_owned(),
    )
}

fn assert_oidc_unavailable(dto: &Value) {
    assert_eq!(dto["oidcEnabled"], false);
    assert!(dto["oidcProviderName"].is_null());
    assert!(dto.get("authMode").is_none());
    assert!(dto.get("localEnabled").is_none());
}

fn error_code(payload: &Value) -> &str {
    payload["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("expected an error envelope, got {payload}"))
}

fn enrollment_code(data: &Value) -> String {
    assert_eq!(data.as_object().unwrap().len(), 3);
    assert!(!data["prepareToken"].as_str().unwrap().is_empty());
    let secret = data["totpSecret"].as_str().expect("TOTP secret");
    let uri = data["otpauthUri"].as_str().expect("enrollment URI");
    assert!(uri.starts_with("otpauth://totp/"));
    assert!(uri.contains(&format!("secret={secret}")));
    mailx_server::auth::totp::compute_totp_at(secret, Utc::now().timestamp() as u64).unwrap()
}

fn next_totp_code(secret: &str) -> String {
    // Registration consumed the current step. The verifier accepts one step of clock skew.
    mailx_server::auth::totp::compute_totp_at(secret, Utc::now().timestamp() as u64 + 30).unwrap()
}

fn recovery_codes(data: &Value) -> Vec<&str> {
    let codes = data["recoveryCodes"].as_array().expect("recovery codes");
    assert_eq!(codes.len(), 8);
    codes
        .iter()
        .map(|code| code.as_str().expect("recovery code"))
        .collect()
}

fn proof(code: &str) -> Value {
    json!({ "password": PASSWORD, "totpCode": code })
}

fn password_change(current: &str, replacement: &str) -> Value {
    json!({ "password": current, "newPassword": replacement })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unbound_oidc_keeps_local_registration_and_login_available() {
    let harness = Harness::with_oidc_provider();
    let session = "/api/v1/auth/session";
    let before = harness.auth_data(get(session, None)).await;
    assert_anonymous_session(&before);
    assert_oidc_unavailable(&before);
    assert_eq!(before["setupRequired"], true);

    let pending = harness
        .auth_data(post_json(
            SETUP_PREPARE,
            json!({
                "email": "pending@example.test",
                "password": PASSWORD,
            }),
        ))
        .await;
    let login_route = "/api/v1/auth/oidc/login";
    let refused = harness.send(get(login_route, None)).await;
    assert_eq!(refused.status(), StatusCode::NOT_FOUND);
    assert!(!refused.headers().contains_key(header::SET_COOKIE));
    let callback = harness
        .send(get(
            "/api/v1/auth/oidc/callback?code=unbound&state=unknown",
            None,
        ))
        .await;
    assert_eq!(callback.status(), StatusCode::FOUND);
    assert_eq!(
        callback.headers()[header::LOCATION],
        "/?auth_error=oidc_disabled"
    );
    assert!(!callback.headers().contains_key(header::SET_COOKIE));
    assert_eq!(
        harness.auth_data(get(session, None)).await["setupRequired"],
        true
    );

    let owner = setup_owner(&harness).await;
    let complete =
        json!({"prepareToken": pending["prepareToken"], "totpCode": enrollment_code(&pending)});
    harness
        .assert_auth_error(
            post_json(SETUP_COMPLETE, complete),
            StatusCode::CONFLICT,
            "setup_unavailable",
        )
        .await;
    let after = harness.auth_data(get(session, None)).await;
    assert_anonymous_session(&after);
    assert_oidc_unavailable(&after);
    assert_eq!(after["setupRequired"], false);
    assert_eq!(
        harness.send(get(login_route, None)).await.status(),
        StatusCode::NOT_FOUND
    );

    let (browser, dto) = harness.issued_session(login(json!({}))).await;
    assert_oidc_unavailable(&dto);
    assert_eq!(dto["loginMethod"], "local");
    assert_eq!(browser.instance_id, owner.instance_id);
    assert!(browser.cookie != owner.cookie);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_setup_queue_preserves_the_first_pending_enrollment() {
    let harness = Harness::new();
    let request = || local_setup_request(SETUP_PREPARE);
    let first = harness.auth_data(request()).await;
    for _ in 1..16 {
        harness.auth_data(request()).await;
    }
    harness
        .assert_auth_error(request(), StatusCode::TOO_MANY_REQUESTS, "rate_limited")
        .await;
    let code = enrollment_code(&first);
    let complete = json!({"prepareToken": first["prepareToken"], "totpCode": code});
    harness
        .issued_session(post_json(SETUP_COMPLETE, complete))
        .await;
    wait_for_ready(&harness.app).await;
    harness
        .assert_unauthorized(login(json!({"totpCode": code})), "invalid_totp")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_local_registration_closes_all_setup_routes() {
    let harness = Harness::new();
    let before = harness.auth_data(get("/api/v1/auth/session", None)).await;
    assert_oidc_unavailable(&before);
    assert_eq!(before["setupRequired"], true);
    let credentials = json!({"email": "first@example.test", "password": PASSWORD});
    let prepared = harness
        .auth_data(post_json(SETUP_PREPARE, credentials.clone()))
        .await;
    let complete = json!({
        "prepareToken": prepared["prepareToken"],
        "totpCode": enrollment_code(&prepared),
    });
    let other = json!({"email": "second@example.test", "password": PASSWORD});
    let (first, second) = tokio::join!(
        harness.send(post_json(SETUP_COMPLETE, complete.clone())),
        harness.send(post_json(SETUP, other.clone())),
    );
    let verified_totp = first.status() == StatusCode::OK;
    let (winner, loser, expected_owner) = if verified_totp {
        (
            first,
            second,
            json!({"email": "first@example.test", "displayName": "first", "totpEnabled": true}),
        )
    } else {
        (
            second,
            first,
            json!({"email": "second@example.test", "displayName": "second", "totpEnabled": false}),
        )
    };
    assert_eq!(winner.status(), StatusCode::OK);
    assert_eq!(loser.status(), StatusCode::CONFLICT);
    assert!(!loser.headers().contains_key(header::SET_COOKIE));
    assert_eq!(error_code(&body_json(loser).await), "setup_unavailable");
    let cookie = cookie_from(&winner);
    let data = body_json(winner).await;
    assert_setup_result(&data["data"], verified_totp);
    let issued = &data["data"]["session"];
    assert_eq!(issued["owner"], expected_owner);
    assert_eq!(issued["loginMethod"], "local");
    let owner = Session {
        name: "mailx_web_session".into(),
        cookie,
        csrf: issued["csrfToken"].as_str().unwrap().to_owned(),
        instance_id: session_instance_id(issued),
    };
    wait_for_ready(&harness.app).await;
    let runtime = harness.runtime();
    let after = harness.auth_data(get("/api/v1/auth/session", None)).await;
    assert_anonymous_session(&after);
    assert_eq!(after["setupRequired"], false);
    for (route, payload) in [
        (SETUP, other),
        (SETUP_PREPARE, credentials),
        (SETUP_COMPLETE, complete),
    ] {
        harness
            .assert_auth_error(
                post_json(route, payload),
                StatusCode::CONFLICT,
                "setup_unavailable",
            )
            .await;
    }
    assert!(Arc::ptr_eq(&runtime, &harness.runtime()));
    drop(runtime);
    let (data, config) = harness.stop().await;
    let reopened = Harness::open(data, config);
    wait_for_ready(&reopened.app).await;
    let resumed = reopened
        .auth_data(get("/api/v1/auth/session", Some(&owner)))
        .await;
    assert_eq!(session_instance_id(&resumed), owner.instance_id);
    assert_eq!(resumed["owner"], expected_owner);
    assert_eq!(resumed["loginMethod"], "local");
    reopened
        .assert_auth_error(
            local_setup_request(SETUP),
            StatusCode::CONFLICT,
            "setup_unavailable",
        )
        .await;
    assert!(reopened.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn password_setup_skips_totp_and_login_lifetime_follows_remember_me() {
    let harness = Harness::new();
    harness.assert_signed_out(None).await;
    let (owner, setup) = harness.issued_session(local_setup_request(SETUP)).await;
    wait_for_ready(&harness.app).await;

    let mut browsers = Vec::new();
    for (options, lifetime) in [
        (json!({}), 12 * 3600),
        (json!({ "rememberMe": false }), 12 * 3600),
        (json!({ "rememberMe": true }), 30 * 86_400),
    ] {
        let started = Utc::now().timestamp();
        let (browser, dto) = harness.issued_session(login(options)).await;
        let deadline = dto["expiresAt"].as_i64().unwrap();
        assert!(
            (started..=Utc::now().timestamp()).contains(&(deadline - lifetime)),
            "expected {lifetime}s session, got deadline {deadline} for login started at {started}"
        );
        assert_eq!(dto["owner"]["totpEnabled"], false);
        assert_eq!(browser.instance_id, owner.instance_id);
        browsers.push(browser);
    }

    harness
        .assert_unauthorized(
            owner.post(REVOKE_OTHERS, json!({ "password": "wrong passphrase" })),
            "invalid_credentials",
        )
        .await;
    let revoke = || owner.post(REVOKE_OTHERS, json!({ "password": PASSWORD }));
    assert_eq!(harness.auth_data(revoke()).await["revokedCount"], 3);
    for browser in &browsers {
        harness.assert_signed_out(Some(browser)).await;
    }
    assert_eq!(harness.auth_data(revoke()).await["revokedCount"], 0);
    let survivor = harness
        .auth_data(get("/api/v1/auth/session", Some(&owner)))
        .await;
    assert_eq!(session_instance_id(&survivor), owner.instance_id);
    assert_eq!(survivor["owner"], setup["session"]["owner"]);
    assert_eq!(survivor["loginMethod"], "local");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn password_change_preserves_the_deadline_and_revokes_previous_browser_access() {
    let harness = Harness::configured(&[]);
    let other = setup_owner(&harness).await;
    let (browser, original) = harness
        .issued_session(login(json!({ "rememberMe": true })))
        .await;
    // A distinctive remaining lifetime catches renewal even within the same second.
    let deadline = Utc::now().timestamp() + 3600;
    harness.set_session_expiry(&browser, deadline);
    let id = import_picture(&harness, &browser).await;
    let prepare = format!("/api/v1/emails/{id}/body/prepare");
    let prepared = harness.auth_data(browser.post(&prepare, json!({}))).await;
    let document = format!("/body/{id}/{}", prepared["documentToken"].as_str().unwrap());
    assert_eq!(
        harness.send(get(&document, None)).await.status(),
        StatusCode::OK
    );
    let mut events = harness.open_events(&other, None).await;

    let new_pass = "é".repeat(4); // Eight UTF-8 bytes.
    let (current, changed) = harness
        .issued_session(browser.post(CHANGE_PASSWORD, password_change(PASSWORD, &new_pass)))
        .await;
    harness.assert_rotation(&browser, &other, &current).await;
    assert_eq!(changed["session"]["expiresAt"], deadline);
    assert_eq!(changed["session"]["loginMethod"], "local");
    assert_eq!(changed["session"]["owner"], original["owner"]);
    for revoked in [&browser, &other] {
        harness
            .assert_unauthorized(
                revoked.post(CHANGE_PASSWORD, password_change(&new_pass, PASSWORD)),
                "unauthenticated",
            )
            .await;
    }
    harness
        .runtime()
        .emit_sse("after-password-change", json!(null));
    let next = tokio::time::timeout(Duration::from_secs(2), events.frame())
        .await
        .expect("revoked stream closes promptly");
    assert!(next.is_none());
    assert_eq!(
        harness.send(get(&document, None)).await.status(),
        StatusCode::NOT_FOUND
    );
    let renewed = harness.auth_data(current.post(&prepare, json!({}))).await;
    let fresh_document = format!("/body/{id}/{}", renewed["documentToken"].as_str().unwrap());
    assert_eq!(
        harness.send(get(&fresh_document, None)).await.status(),
        StatusCode::OK
    );
    harness
        .assert_unauthorized(login(json!({})), "invalid_credentials")
        .await;
    let (signed_in, _) = harness
        .issued_session(login(json!({ "password": new_pass })))
        .await;
    assert_eq!(signed_in.instance_id, current.instance_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn password_change_rejects_expiry_invalid_lengths_and_failed_or_limited_proof() {
    let harness = Harness::new();
    let expired = setup_owner(&harness).await;
    let (browser, original) = harness.issued_session(login(json!({}))).await;
    harness.set_session_expiry(&expired, Utc::now().timestamp() - 1);
    let replacement = "replacement passphrase";
    let valid = password_change(PASSWORD, replacement);
    harness
        .assert_unauthorized(
            expired.post(CHANGE_PASSWORD, valid.clone()),
            "unauthenticated",
        )
        .await;
    for invalid in ["x".repeat(7), "é".repeat(128) + "x"] {
        harness
            .assert_auth_error(
                browser.post(CHANGE_PASSWORD, password_change(PASSWORD, &invalid)),
                StatusCode::BAD_REQUEST,
                "validation",
            )
            .await;
    }
    harness
        .assert_unauthorized(
            browser.post(
                CHANGE_PASSWORD,
                password_change("wrong passphrase", replacement),
            ),
            "invalid_credentials",
        )
        .await;
    // Extend the failed proof's lockout in this isolated instance to avoid timing the backoff.
    let blocked = rusqlite::Connection::open(harness.data.path().join(AUTH_DB))
        .unwrap()
        .execute(
            "UPDATE login_rate_limits SET blocked_until = ?1 WHERE rate_key = 'reauth'",
            [Utc::now().timestamp() + 600],
        )
        .unwrap();
    assert_eq!(blocked, 1);
    harness
        .assert_auth_error(
            browser.post(CHANGE_PASSWORD, valid),
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
        )
        .await;
    let unchanged = harness
        .auth_data(get("/api/v1/auth/session", Some(&browser)))
        .await;
    assert!(unchanged == original);
    let (another, _) = harness.issued_session(login(json!({}))).await;
    assert_eq!(another.instance_id, browser.instance_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn password_change_consumes_a_fresh_totp_and_preserves_recovery_codes() {
    let harness = Harness::new();
    let (browser, setup, secret) = setup_with_totp(&harness).await;
    let replacement = "replacement passphrase";
    let mut payload = password_change(PASSWORD, replacement);
    payload["totpCode"] = json!("invalid");
    harness
        .assert_unauthorized(
            browser.post(CHANGE_PASSWORD, payload.clone()),
            "invalid_totp",
        )
        .await;
    let code = next_totp_code(&secret);
    payload["totpCode"] = json!(code);
    let (current, changed) = harness
        .issued_session(browser.post(CHANGE_PASSWORD, payload))
        .await;
    assert_eq!(changed["session"]["owner"], setup["session"]["owner"]);
    assert_eq!(
        changed["session"]["expiresAt"],
        setup["session"]["expiresAt"]
    );
    harness.assert_signed_out(Some(&browser)).await;
    let status = harness
        .auth_data(get("/api/v1/auth/totp/status", Some(&current)))
        .await;
    assert_eq!(status["remainingRecoveryCodes"], 8);
    assert_eq!(
        status["recoveryCodesVersion"],
        setup["recoveryCodesVersion"]
    );
    harness
        .assert_unauthorized(
            login(json!({ "password": replacement, "totpCode": code })),
            "invalid_totp",
        )
        .await;
    let (other, _) = harness
        .issued_session(login(json!({
            "password": replacement, "totpCode": recovery_codes(&setup)[0],
        })))
        .await;
    assert_eq!(other.instance_id, current.instance_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn totp_enrollment_is_session_bound_and_factor_changes_preserve_the_deadline() {
    let harness = Harness::new();
    let other = setup_owner(&harness).await;
    let (browser, original) = harness
        .issued_session(login(json!({ "rememberMe": true })))
        .await;
    harness
        .assert_unauthorized(
            browser.post(ENABLE_PREPARE, json!({ "password": "wrong passphrase" })),
            "invalid_credentials",
        )
        .await;
    let prepared = harness
        .auth_data(browser.post(ENABLE_PREPARE, json!({ "password": PASSWORD })))
        .await;
    let token = prepared["prepareToken"].as_str().expect("enrollment token");
    assert!(!token.is_empty());
    let complete = |code: &str| json!({ "prepareToken": token, "totpCode": code });
    let code = enrollment_code(&prepared);
    harness
        .assert_auth_error(
            other.post(ENABLE_COMPLETE, complete(&code)),
            StatusCode::FORBIDDEN,
            "invalid_prepare_token",
        )
        .await;
    harness
        .assert_unauthorized(
            browser.post(ENABLE_COMPLETE, complete("invalid")),
            "invalid_totp",
        )
        .await;

    let (enabled, result) = harness
        .issued_session(browser.post(ENABLE_COMPLETE, complete(&code)))
        .await;
    harness.assert_rotation(&browser, &other, &enabled).await;
    assert_eq!(result["session"]["loginMethod"], "local");
    assert_eq!(result["session"]["expiresAt"], original["expiresAt"]);
    assert_eq!(result["session"]["owner"]["totpEnabled"], true);
    let codes = recovery_codes(&result);
    harness
        .assert_unauthorized(login(json!({ "totpCode": code })), "invalid_totp")
        .await;

    let (second, _) = harness
        .issued_session(login(json!({ "totpCode": codes[0] })))
        .await;
    harness
        .assert_unauthorized(enabled.post(DISABLE, proof(codes[0])), "invalid_totp")
        .await;
    harness
        .assert_unauthorized(
            enabled.post(
                DISABLE,
                json!({ "password": "wrong passphrase", "totpCode": codes[1] }),
            ),
            "invalid_credentials",
        )
        .await;
    let (disabled, result) = harness
        .issued_session(enabled.post(DISABLE, proof(codes[1])))
        .await;
    harness.assert_rotation(&enabled, &second, &disabled).await;
    assert_eq!(result["session"]["loginMethod"], "local");
    assert_eq!(result["session"]["expiresAt"], original["expiresAt"]);
    assert_eq!(result["session"]["owner"]["totpEnabled"], false);
    let status = harness
        .auth_data(get("/api/v1/auth/totp/status", Some(&disabled)))
        .await;
    assert_eq!(status["remainingRecoveryCodes"], 0);
    assert_eq!(status["recoveryCodesVersion"], Value::Null);
    harness
        .assert_auth_error(
            disabled.post(ENABLE_COMPLETE, complete(&code)),
            StatusCode::FORBIDDEN,
            "invalid_prepare_token",
        )
        .await;
    let (_, signed_in) = harness.issued_session(login(json!({}))).await;
    assert_eq!(signed_in["owner"]["totpEnabled"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verified_totp_setup_requires_a_factor_and_regeneration_invalidates_the_previous_codes() {
    let harness = Harness::new();
    let (owner, setup, secret) = setup_with_totp(&harness).await;
    let original = recovery_codes(&setup);
    let status = || harness.auth_data(get("/api/v1/auth/totp/status", Some(&owner)));
    assert_eq!(
        status().await["recoveryCodesVersion"],
        setup["recoveryCodesVersion"]
    );
    harness
        .assert_unauthorized(login(json!({})), "totp_required")
        .await;
    for path in [DISABLE, REGENERATE, REVOKE_OTHERS] {
        let missing = owner.post(path, json!({ "password": PASSWORD }));
        harness.assert_unauthorized(missing, "totp_required").await;
    }

    let wrong = json!({ "password": "wrong passphrase", "totpCode": original[0] });
    harness
        .assert_unauthorized(owner.post(REGENERATE, wrong), "invalid_credentials")
        .await;
    let result = harness
        .auth_data(owner.post(REGENERATE, proof(original[0])))
        .await;
    let fresh = recovery_codes(&result);
    assert_ne!(
        result["recoveryCodesVersion"],
        setup["recoveryCodesVersion"]
    );
    assert_eq!(
        status().await["recoveryCodesVersion"],
        result["recoveryCodesVersion"]
    );
    harness
        .assert_unauthorized(login(json!({ "totpCode": original[1] })), "invalid_totp")
        .await;

    let code = next_totp_code(&secret);
    let (other, _) = harness
        .issued_session(login(json!({ "totpCode": code })))
        .await;
    harness
        .assert_unauthorized(owner.post(REVOKE_OTHERS, proof(&code)), "invalid_totp")
        .await;
    let wrong = json!({ "password": "wrong passphrase", "totpCode": fresh[0] });
    harness
        .assert_unauthorized(owner.post(REVOKE_OTHERS, wrong), "invalid_credentials")
        .await;
    let revoked = harness
        .auth_data(owner.post(REVOKE_OTHERS, proof(fresh[0])))
        .await;
    assert_eq!(revoked["revokedCount"], 1);
    assert_eq!(
        status().await["recoveryCodesVersion"],
        result["recoveryCodesVersion"]
    );
    harness.assert_signed_out(Some(&other)).await;
    harness
        .assert_unauthorized(owner.post(REGENERATE, proof(fresh[0])), "invalid_totp")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_security_actions_reject_csrf_from_another_owner_session() {
    let harness = Harness::new();
    let (local, setup, secret) = setup_with_totp(&harness).await;
    let (sibling, _) = harness
        .issued_session(login(json!({ "totpCode": recovery_codes(&setup)[0] })))
        .await;
    assert_eq!(sibling.instance_id, local.instance_id);
    let code = next_totp_code(&secret);
    for (path, payload) in [
        (
            CHANGE_PASSWORD,
            json!({ "password": PASSWORD, "totpCode": code, "newPassword": "replacement passphrase" }),
        ),
        (ENABLE_PREPARE, json!({ "password": PASSWORD })),
        (
            ENABLE_COMPLETE,
            json!({ "prepareToken": "pending", "totpCode": "123456" }),
        ),
        (DISABLE, proof(&code)),
        (REGENERATE, proof(&code)),
        (REVOKE_OTHERS, proof(&code)),
    ] {
        harness
            .assert_unauthorized(post_json(path, payload.clone()), "unauthenticated")
            .await;
        for csrf in [None, Some(sibling.csrf.as_str())] {
            let request = write("POST", path, &local, csrf, payload.clone());
            harness
                .assert_auth_error(request, StatusCode::FORBIDDEN, "csrf_invalid")
                .await;
        }
        let mut foreign = local.post(path, payload);
        foreign
            .headers_mut()
            .insert(header::ORIGIN, BODY_ORIGIN.parse().unwrap());
        harness
            .assert_auth_error(foreign, StatusCode::FORBIDDEN, "csrf_invalid")
            .await;
    }

    // Rejected requests must leave the valid factor available to its owner.
    let result = harness
        .auth_data(local.post(REGENERATE, proof(&code)))
        .await;
    assert!(recovery_codes(&result) != recovery_codes(&setup));
    harness
        .assert_unauthorized(login(json!({ "totpCode": code })), "invalid_totp")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_event_stream_ends_at_the_session_deadline() {
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let expiry = chrono::Utc::now().timestamp() + 2;
    harness.set_session_expiry(&owner, expiry);
    let mut events = harness.open_events(&owner, None).await;
    let runtime = harness.runtime();
    let emit_after_expiry = async {
        let delay = expiry * 1000 - chrono::Utc::now().timestamp_millis() + 10;
        tokio::time::sleep(std::time::Duration::from_millis(delay.max(0) as u64)).await;
        runtime.emit_sse("after-expiry", json!(null));
    };
    let (next, ()) = tokio::join!(events.frame(), emit_after_expiry);
    assert!(next.is_none());
    harness.assert_signed_out(Some(&owner)).await;
    assert!(Arc::ptr_eq(&runtime, &harness.runtime()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoking_another_browser_ends_its_stream_before_queued_events() {
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (other, _) = harness
        .issued_session(login(json!({"rememberMe":true})))
        .await;
    let mut events = harness.open_events(&other, None).await;
    let mut unpolled = harness
        .send(get("/api/v1/events", Some(&other)))
        .await
        .into_body();
    let runtime = harness.runtime();
    let result = harness
        .auth_data(owner.post(REVOKE_OTHERS, json!({"password": PASSWORD})))
        .await;
    assert_eq!(result["revokedCount"], 1);
    runtime.emit_sse("session-test", json!(null));
    let next = tokio::time::timeout(std::time::Duration::from_secs(2), events.frame())
        .await
        .expect("revoked stream closes promptly");
    assert!(next.is_none());
    assert!(unpolled.frame().await.is_none(), "revoked before ready");
    assert!(Arc::ptr_eq(&runtime, &harness.runtime()));
    harness.assert_signed_out(Some(&other)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revocation_during_upload_prevents_import_and_staging() {
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (other, _) = harness.issued_session(login(json!({}))).await;
    let folder = harness
        .runtime()
        .core
        .create_local_folder("Imports", None)
        .unwrap();
    let import = format!("folders/{}/import", folder.id);
    let inline = "drafts/d1/inline-images?expectedRevision=1";
    let signature = "signatures/images";
    let mut pending = Vec::new();
    for (path, binary) in [
        (import.as_str(), false),
        ("drafts/d1/attachments?expectedRevision=1", false),
        (inline, false),
        (inline, true),
        (signature, false),
        (signature, true),
        ("templates/attachments", false),
        ("e2ee/backup/preview", false),
        ("e2ee/backup/import", false),
    ] {
        let (reading, started) = tokio::sync::oneshot::channel();
        let (resume, resumed) = tokio::sync::oneshot::channel();
        let (mut parts, _) = other
            .post(&format!("/api/v1/{path}"), json!({}))
            .into_parts();
        let content = if binary {
            parts
                .headers
                .insert(header::CONTENT_TYPE, "image/png".parse().unwrap());
            mailx_core::MailxCore::body_test_png(2, 2)
        } else {
            parts.headers.insert(
                header::CONTENT_TYPE,
                "multipart/form-data; boundary=upload".parse().unwrap(),
            );
            b"--upload\r\nContent-Disposition: form-data; name=\"file\"; filename=\"mail.eml\"\r\n\r\n\
              Subject: test\r\n\r\nMail\r\n--upload\r\nContent-Disposition: form-data; name=\"request\"\r\n\r\n{}\r\n--upload--\r\n".to_vec()
        };
        let body = Body::from_stream(futures_util::stream::once(async move {
            reading.send(()).unwrap();
            resumed.await.unwrap();
            Ok::<_, std::io::Error>(bytes::Bytes::from(content))
        }));
        let request = Request::from_parts(parts, body);
        let response = tokio::spawn(harness.app.clone().oneshot(request));
        started
            .await
            .expect("handler accepted the session and requested the body");
        pending.push((path, resume, response));
    }
    let result = harness
        .auth_data(owner.post(REVOKE_OTHERS, json!({"password": PASSWORD})))
        .await;
    assert_eq!(result["revokedCount"], 1);
    for (path, resume, response) in pending {
        resume.send(()).unwrap();
        let response = response.await.unwrap().unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(
            error_code(&body_json(response).await),
            "unauthenticated",
            "{path}"
        );
    }
    let listed = harness
        .auth_data(owner.post(
            "/api/v1/rpc/emails_list",
            json!({"query": {"folderId": folder.id}}),
        ))
        .await;
    assert_eq!(listed["items"], json!([]));
    for entry in std::fs::read_dir(harness.data.path().join("mail")).unwrap() {
        assert!(
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".local-import-")
        );
    }
}

#[tokio::test]
async fn local_auth_requires_readable_owner_at_startup() {
    let (data, _) = Harness::new().stop().await;
    // SQLite can open the database and run SELECT 1, but the owner query fails.
    rusqlite::Connection::open(data.path().join(AUTH_DB))
        .unwrap()
        .execute_batch(
            "DROP TABLE owner;
             CREATE VIEW owner AS SELECT * FROM missing_owner;",
        )
        .unwrap();

    let error = assert_instance_rejected(data.path(), Some("ab".repeat(32))).await;
    assert!(error.contains("missing_owner"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn losing_the_registered_owner_cannot_reopen_setup() {
    let harness = Harness::new();
    setup_owner(&harness).await;
    let deleted = rusqlite::Connection::open(harness.data.path().join(AUTH_DB))
        .unwrap()
        .execute("DELETE FROM owner", [])
        .unwrap();
    assert_eq!(deleted, 1);
    harness.assert_unready("owner record").await;
    for request in [
        get("/api/v1/auth/session", None),
        local_setup_request(SETUP),
    ] {
        harness
            .assert_auth_error(request, StatusCode::INTERNAL_SERVER_ERROR, "internal")
            .await;
    }
    let (data, _) = harness.stop().await;
    let error = assert_instance_rejected(data.path(), Some("ab".repeat(32))).await;
    assert!(error.contains("Missing owner"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_reset_ends_an_open_stream_before_the_next_mail_event() {
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let mut events = harness.open_events(&owner, None).await;
    let runtime = harness.runtime();
    runtime.emit_sse("before-reset", json!(null));
    let first = events.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(
        std::str::from_utf8(&first)
            .unwrap()
            .contains("before-reset")
    );

    // Poll the open stream first so the CLI revocation happens during its wait for mail.
    let (next, ()) = tokio::join!(
        biased;
        tokio::time::timeout(Duration::from_secs(10), events.frame()),
        async {
            let reset = reset_owner(harness.data.path(), Some("ab".repeat(32))).await;
            assert!(reset.success(), "reset-owner exited with {reset}");
            runtime.emit_sse("mailx://new-mail", json!({
                "count": 1,
                "messages": [{"subject": "After reset"}]
            }));
        },
    );
    assert!(next.expect("revoked stream closes promptly").is_none());
    harness.assert_signed_out(Some(&owner)).await;
    assert!(Arc::ptr_eq(&runtime, &harness.runtime()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probes_answer_without_a_session() {
    let harness = Harness::new();

    let health = harness.send(get("/api/v1/healthz", None)).await;
    assert_eq!(health.status(), StatusCode::OK);

    let ready = harness.send(get(READYZ, None)).await;
    assert_eq!(ready.status(), StatusCode::OK);
    assert_eq!(body_json(ready).await["status"], "setup_required");
    assert!(harness.state.ready_runtime().is_none());
    assert!(harness.data.path().join(AUTH_DB).is_file());
    assert!(
        !std::fs::read_dir(harness.data.path().join("mail"))
            .unwrap()
            .any(|entry| entry
                .unwrap()
                .path()
                .extension()
                .is_some_and(|ext| ext == "sqlite3"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readiness_tracks_auth_tables_while_the_mailbox_is_running() {
    let mut harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let auth_path = harness.data.path().join(AUTH_DB);
    let change_schema = |sql: &str| {
        rusqlite::Connection::open(&auth_path)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    };
    for table in [
        "owner",
        "sessions",
        "oidc_binding",
        "recovery_codes",
        "web_session_details",
        "web_login_failure_buckets",
    ] {
        let runtime = harness.runtime();
        change_schema(&format!(
            "ALTER TABLE {table} RENAME TO unavailable_{table}"
        ));
        harness.assert_unready(table).await;
        assert!(Arc::ptr_eq(&runtime, &harness.runtime()));

        change_schema(&format!(
            "ALTER TABLE unavailable_{table} RENAME TO {table}"
        ));
        wait_for_ready(&harness.app).await;
        let session = harness
            .auth_data(get("/api/v1/auth/session", Some(&owner)))
            .await;
        assert_eq!(session["authenticated"], true, "restored {table}");
    }

    // SQLite rewrites dependent views on column rename. Reinstall the original
    // view so a missing column in its OIDC predicate also breaks session reads.
    let session_view: String = rusqlite::Connection::open(&auth_path)
        .unwrap()
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type = 'view' AND name = 'owner_sessions'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    for (table, column) in [
        ("owner", "display_name"),
        ("owner", "totp_secret"),
        ("sessions", "csrf_token"),
        ("sessions", "login_method"),
        ("sessions", "created_at"),
        ("web_session_details", "claim_through"),
        ("web_login_failure_buckets", "attempts"),
        ("oidc_binding", "subject"),
    ] {
        let field = format!("{table}.{column}");
        let runtime = Arc::downgrade(&harness.runtime());
        let rename_column = |from: &str, to: &str| {
            change_schema(&format!(
                "BEGIN; DROP VIEW owner_sessions;
                 ALTER TABLE {table} RENAME COLUMN {from} TO {to};
                 {session_view}; COMMIT;"
            ));
        };
        let unavailable = format!("unavailable_{column}");
        rename_column(column, &unavailable);
        harness.assert_unready(&field).await;
        assert!(runtime.ptr_eq(&Arc::downgrade(&harness.runtime())));

        let (data, config) = harness.stop().await;
        assert!(runtime.upgrade().is_none());
        assert!(
            AppState::new(config.clone()).is_err(),
            "restart accepted missing {field}"
        );

        rename_column(&unavailable, column);
        harness = Harness::open(data, config);
        wait_for_ready(&harness.app).await;
        let session = harness
            .auth_data(get("/api/v1/auth/session", Some(&owner)))
            .await;
        assert_eq!(
            session_instance_id(&session),
            owner.instance_id,
            "restored {field}"
        );
    }
    assert!(harness.state.shutdown().await);
}

async fn register_with_blocked_mailbox() -> (Harness, Session, Value) {
    let harness = Harness::new();
    let (owner, setup, _) = setup_with_totp(&harness).await;
    let harness = reopen_with_blocked_mailbox(harness, &owner).await;
    (harness, owner, setup)
}

async fn reopen_with_blocked_mailbox(harness: Harness, owner: &Session) -> Harness {
    let (data, config) = harness.stop().await;
    // Model a crash after the registration commit but before the first open.
    let database = mail_database(data.path(), owner.instance_id);
    std::fs::remove_file(&database).unwrap();
    std::fs::create_dir(&database).unwrap();
    rusqlite::Connection::open(data.path().join(AUTH_DB))
        .unwrap()
        .execute("UPDATE instance SET setup_state = 'registered'", [])
        .unwrap();
    let harness = Harness::open(data, config);
    harness.wait_for_mailbox_failure(owner).await;
    std::fs::remove_dir(database).unwrap();
    harness
}

fn block_mailbox_retry(harness: &Harness, owner: &Session) -> rusqlite::Connection {
    // Hold Core's WAL setup until the test has observed the opening state.
    let database = mail_database(harness.data.path(), owner.instance_id);
    std::fs::File::create_new(&database).unwrap();
    mailx_core::initialize_bound_database(&database, owner.instance_id).unwrap();
    let lock = rusqlite::Connection::open(&database).unwrap();
    lock.execute_batch("BEGIN EXCLUSIVE").unwrap();
    lock
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mailbox_failure_preserves_owner_access_and_concurrent_retries_share_one_open() {
    let (harness, owner, setup) = register_with_blocked_mailbox().await;
    let codes = recovery_codes(&setup);
    let failed = harness.assert_startup_snapshot(&owner).await;
    let failed_revision = failed["revision"].as_u64().unwrap();
    for request in [
        get(STARTUP, None),
        post_json(RPC_STATUS, json!({})),
        post_json(RETRY, json!({})),
        post_json(RPC_RETRY, json!({})),
    ] {
        harness
            .assert_unauthorized(request, "unauthenticated")
            .await;
    }
    for path in [RETRY, RPC_RETRY] {
        harness
            .assert_auth_error(
                write("POST", path, &owner, None, json!({})),
                StatusCode::FORBIDDEN,
                "csrf_invalid",
            )
            .await;
    }
    let logout = harness
        .auth_data(owner.post("/api/v1/auth/logout", json!({})))
        .await;
    assert_eq!(logout["loggedOut"], true);
    harness.assert_signed_out(Some(&owner)).await;
    let (browser, _) = harness
        .issued_session(login(json!({ "totpCode": codes[0] })))
        .await;
    assert_eq!(browser.instance_id, owner.instance_id);
    assert_eq!(harness.assert_startup_snapshot(&browser).await, failed);

    let lock = block_mailbox_retry(&harness, &browser);
    let (rest, rpc) = tokio::join!(
        harness.auth_data(browser.post(RETRY, json!({}))),
        harness.auth_data(browser.post(RPC_RETRY, json!({}))),
    );
    assert_eq!(rest, rpc);
    assert_eq!(rest["state"], "initializing");
    assert_eq!(rest["revision"], failed_revision + 1);
    harness.assert_mailbox_unavailable(&browser).await;
    assert_eq!(harness.assert_startup_snapshot(&browser).await, rest);
    drop(lock);

    wait_for_ready(&harness.app).await;
    let ready = harness.assert_startup_snapshot(&browser).await;
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["revision"], failed_revision + 2);
    let runtime = harness.runtime();
    assert_eq!(
        harness.auth_data(browser.post(RETRY, json!({}))).await,
        ready
    );
    assert!(Arc::ptr_eq(&runtime, &harness.runtime()));
    let accounts = harness.send(get("/api/v1/accounts", Some(&browser))).await;
    assert_eq!(accounts.status(), StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mailbox_retry_rejects_foreign_mail_files_until_the_original_is_restored() {
    let (harness, owner, _) = register_with_blocked_mailbox().await;
    // The other owner uses the same deployment key but has a different instance id.
    let foreign = Harness::new();
    let other_owner = setup_owner(&foreign).await;
    let (other, _) = foreign.stop().await;
    let vault = harness.data.path().join("mail/vault.enc");
    let original = std::fs::read(&vault).unwrap();
    std::fs::copy(other.path().join("mail/vault.enc"), &vault).unwrap();
    harness.assert_retry_rejected(&owner).await;

    std::fs::write(vault, original).unwrap();
    let database = mail_database(harness.data.path(), owner.instance_id);
    std::fs::copy(
        mail_database(other.path(), other_owner.instance_id),
        &database,
    )
    .unwrap();
    let before = instance_snapshot(&harness.data.path().join("mail"));
    harness.assert_retry_rejected(&owner).await;
    let reset = reset_owner(harness.data.path(), Some("ab".repeat(32))).await;
    assert_eq!(reset.code(), Some(1));
    assert_eq!(instance_snapshot(&harness.data.path().join("mail")), before);
    std::fs::remove_file(database).unwrap();

    harness.auth_data(owner.post(RPC_RETRY, json!({}))).await;
    wait_for_ready(&harness.app).await;
    assert!(mail_database(harness.data.path(), owner.instance_id).is_file());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mailbox_retry_rejects_a_database_link_outside_the_instance() {
    let (harness, owner, _) = register_with_blocked_mailbox().await;
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("empty.sqlite3");
    std::fs::write(&target, []).unwrap();
    let database = mail_database(harness.data.path(), owner.instance_id);
    std::fs::hard_link(&target, &database).unwrap();
    harness.assert_retry_rejected(&owner).await;

    std::fs::remove_file(&database).unwrap();
    harness.auth_data(owner.post(RETRY, json!({}))).await;
    wait_for_ready(&harness.app).await;
    assert!(database.is_file());
    assert_eq!(std::fs::metadata(target).unwrap().len(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn business_routes_refuse_anonymous_reads() {
    let harness = Harness::new();

    for path in ["/api/v1/settings", "/api/v1/accounts", "/api/v1/drafts"] {
        let response = harness.send(get(path, None)).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(
            error_code(&body_json(response).await),
            "unauthenticated",
            "{path}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writes_need_the_session_bound_csrf_token() {
    let harness = Harness::new();
    let session = setup_owner(&harness).await;

    let without = harness
        .send(write(
            "PATCH",
            "/api/v1/settings",
            &session,
            None,
            json!({}),
        ))
        .await;
    assert_eq!(without.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body_json(without).await), "csrf_invalid");

    let wrong = harness
        .send(write(
            "PATCH",
            "/api/v1/settings",
            &session,
            Some("not-the-token"),
            json!({}),
        ))
        .await;
    assert_eq!(wrong.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body_json(wrong).await), "csrf_invalid");

    let accepted = harness
        .send(write(
            "PATCH",
            "/api/v1/settings",
            &session,
            Some(&session.csrf),
            json!({ "general": { "language": "en" } }),
        ))
        .await;
    assert_eq!(accepted.status(), StatusCode::OK);
    assert_eq!(body_json(accepted).await["data"]["effectiveLocale"], "en");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_patch_rejects_unknown_fields() {
    let harness = Harness::new();
    let session = setup_owner(&harness).await;

    let response = harness
        .send(write(
            "PATCH",
            "/api/v1/settings",
            &session,
            Some(&session.csrf),
            json!({ "unknownField": true }),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&body_json(response).await), "validation");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writes_from_a_foreign_origin_are_rejected() {
    let harness = Harness::new();
    let session = setup_owner(&harness).await;

    let response = harness
        .send(
            Request::builder()
                .method("PATCH")
                .uri("/api/v1/settings")
                .header(header::COOKIE, session.cookie_header())
                .header(header::ORIGIN, "https://attacker.example")
                .header("x-csrf-token", &session.csrf)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({}).to_string()))
                .expect("request builds"),
        )
        .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body_json(response).await), "csrf_invalid");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_sessions_share_settings_only_within_their_instance() {
    let instance = Harness::new();
    let other = Harness::new();
    let owner = setup_owner(&instance).await;
    let other_owner = setup_owner(&other).await;
    assert_ne!(owner.instance_id, other_owner.instance_id);
    let (browser, _) = instance.issued_session(login(json!({}))).await;
    assert_eq!(browser.instance_id, owner.instance_id);
    assert!(browser.cookie != owner.cookie);
    other.assert_signed_out(Some(&owner)).await;
    instance.assert_signed_out(Some(&other_owner)).await;

    let settings = "/api/v1/settings";
    let changed = instance
        .send(write(
            "PATCH",
            settings,
            &owner,
            Some(&owner.csrf),
            json!({ "general": { "language": "en" } }),
        ))
        .await;
    assert_eq!(changed.status(), StatusCode::OK);
    let (mine, sibling, theirs) = tokio::join!(
        instance.send(get(settings, Some(&owner))),
        instance.send(get(settings, Some(&browser))),
        other.send(get(settings, Some(&other_owner))),
    );
    for response in [mine, sibling] {
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_json(response).await["data"]["effectiveLocale"], "en");
    }
    assert_eq!(theirs.status(), StatusCode::OK);
    assert_eq!(body_json(theirs).await["data"]["effectiveLocale"], "zh-CN");

    assert!(!Arc::ptr_eq(&instance.runtime(), &other.runtime()));
    for (harness, id) in [
        (&instance, owner.instance_id),
        (&other, other_owner.instance_id),
    ] {
        assert!(mail_database(harness.data.path(), id).is_file());
        assert!(harness.data.path().join(AUTH_DB).is_file());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_rpc_commands_report_unsupported() {
    let harness = Harness::new();
    let session = setup_owner(&harness).await;

    let response = harness
        .send(write(
            "POST",
            "/api/v1/rpc/definitely_not_a_command",
            &session,
            Some(&session.csrf),
            json!({}),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let payload = body_json(response).await;
    assert_eq!(payload["ok"], false);
    assert_eq!(error_code(&payload), "unsupported");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn composer_set_inline_validates_editor_sequence_and_draft_reports() {
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let editor = Uuid::new_v4();
    let draft = Uuid::new_v4();
    let report = async |args: Value| {
        let response = harness
            .send(owner.post("/api/v1/rpc/composer_set_inline", args))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        body_json(response).await
    };

    for (args, field) in [
        (json!({ "draftId": draft }), "request"),
        (json!({ "sequence": 1, "draftId": draft }), "request"),
        (json!({ "editorId": editor, "draftId": draft }), "request"),
        (
            json!({ "editorId": "bad-id", "sequence": 1, "draftId": draft }),
            "editorId",
        ),
        (
            json!({ "editorId": editor, "sequence": 1, "draftId": "bad-id" }),
            "draftId",
        ),
        (
            json!({ "editorId": editor, "sequence": 1, "draftId": 42 }),
            "request",
        ),
        (
            json!({ "editorId": editor, "sequence": 1, "draftId": draft, "extra": true }),
            "request",
        ),
    ] {
        let result = report(args.clone()).await;
        assert_eq!(result["ok"], false, "{args}");
        assert_eq!(error_code(&result), "validation", "{args}");
        assert_eq!(result["error"]["field"], field, "{args}");
    }

    for sequence in [json!(0), json!(-1), json!(1.5), json!("1"), Value::Null] {
        let result =
            report(json!({ "editorId": editor, "sequence": sequence, "draftId": draft })).await;
        assert_eq!(result["ok"], false, "sequence {sequence}");
        assert_eq!(error_code(&result), "validation", "sequence {sequence}");
        assert_eq!(result["error"]["field"], "request", "sequence {sequence}");
    }

    for (sequence, draft_id) in [(1, Some(draft)), (2, None), (u64::MAX, None)] {
        let result =
            report(json!({ "editorId": editor, "sequence": sequence, "draftId": draft_id })).await;
        assert_eq!(result["ok"], true, "sequence {sequence}: {result}");
        assert_eq!(result.get("data"), Some(&Value::Null));
    }
}

#[tokio::test]
async fn unlinking_oidc_revokes_only_external_browser_documents() {
    let (harness, owner) = Harness::with_bound_owner().await;
    let (external, _) = harness.oidc_browser(json!({})).await;
    let id = import_picture(&harness, &owner).await;
    let path = format!("/api/v1/emails/{id}/body/prepare");
    let local_body = harness.auth_data(owner.post(&path, json!({}))).await;
    let external_body = harness.auth_data(external.post(&path, json!({}))).await;
    let document = |body: &Value| format!("/body/{id}/{}", body["documentToken"].as_str().unwrap());
    let request = json!({"revision":0, "proof":{"password":PASSWORD}});
    harness
        .auth_data(owner.post("/api/v1/rpc/instance_unbind_oidc", request))
        .await;
    assert_eq!(
        harness
            .send(get(&document(&external_body), None))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        harness
            .send(get(&document(&local_body), None))
            .await
            .status(),
        StatusCode::OK
    );
    harness.assert_signed_out(Some(&external)).await;
    assert!(harness.state.shutdown().await);
}

fn with_bearer(mut request: Request<Body>, token: &str) -> Request<Body> {
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    request
}

fn mcp_rpc(token: &str, method: &str) -> Request<Body> {
    with_bearer(
        post_json(
            "/mcp",
            json!({ "jsonrpc": "2.0", "id": 1, "method": method }),
        ),
        token,
    )
}

async fn assert_mcp_core_not_ready(harness: &Harness, pat: &str) {
    let before = harness.state.startup_status();
    let mut delete = get("/mcp", None);
    *delete.method_mut() = http::Method::DELETE;
    for request in [
        with_bearer(get("/mcp", None), pat),
        mcp_rpc(pat, "initialize"),
        with_bearer(delete, pat),
    ] {
        let response = harness.send(request).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let headers = response.headers();
        assert_eq!(headers[header::CONTENT_TYPE], "application/json");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        assert!(!headers.contains_key(header::WWW_AUTHENTICATE));
        assert!(!headers.contains_key("mcp-session-id"));
        assert_eq!(
            body_json(response).await,
            json!({"ok": false, "error": {
                "code": "coreNotReady",
                "message": "MailX mail runtime is temporarily unavailable"
            }})
        );
    }
    harness
        .assert_unauthorized(mcp_rpc("mxmcp_invalid", "initialize"), "unauthenticated")
        .await;
    assert_eq!(harness.state.startup_status(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_observes_mailbox_failure_retry_and_shutdown_without_restarting_it() {
    let harness = Harness::configured_with(&[], seed_builtin_mcp);
    let owner = setup_owner(&harness).await;
    let created = harness
        .auth_data(owner.post(MCP_TOKENS, json!({ "name": "recovery" })))
        .await;
    let pat = created["token"].as_str().unwrap();
    let harness = reopen_with_blocked_mailbox(harness, &owner).await;
    assert_mcp_core_not_ready(&harness, pat).await;

    let lock = block_mailbox_retry(&harness, &owner);
    let opening = harness.auth_data(owner.post(RETRY, json!({}))).await;
    assert_eq!(opening["state"], "initializing");
    assert_mcp_core_not_ready(&harness, pat).await;
    drop(lock);
    wait_for_ready(&harness.app).await;

    harness
        .assert_auth_error(
            mcp_rpc(pat, "initialize"),
            StatusCode::FORBIDDEN,
            "mcpDisabled",
        )
        .await;
    harness
        .auth_data(owner.post("/api/v1/rpc/mcp_set_enabled", json!({ "enabled": true })))
        .await;
    let response = harness.send(mcp_rpc(pat, "initialize")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut list = mcp_rpc(pat, "tools/list");
    list.headers_mut().insert(
        "mcp-session-id",
        response.headers()["mcp-session-id"].clone(),
    );
    let response = harness.send(list).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        !body_json(response).await["result"]["tools"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    harness.state.begin_shutdown();
    assert_mcp_core_not_ready(&harness, pat).await;
    assert!(harness.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_routes_and_preflights_follow_the_current_settings() {
    let harness = Harness::with_oidc_provider();
    let owner = setup_owner(&harness).await;
    let register = "/api/v1/mcp/oauth/register";
    let preflight = |path: &str| {
        let mut request = get(path, None);
        *request.method_mut() = http::Method::OPTIONS;
        request
    };
    let paths = [
        "/mcp",
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
        "/.well-known/oauth-authorization-server",
        "/.well-known/oauth-authorization-server/mcp",
        "/api/v1/mcp/oauth/token",
        "/api/v1/mcp/oauth/revoke",
        register,
        "/oauth/register",
    ];
    let save = |revision: u32, config: Value| {
        owner.post(
            "/api/v1/rpc/instance_update_mcp",
            json!({"revision":revision,"remoteMcp":config}),
        )
    };
    for path in paths {
        assert_eq!(harness.send(preflight(path)).await.status(), 404, "{path}");
    }
    let builtin = |hosts: Value| json!({"mode":"builtin", "dcrAllowedHosts":hosts});
    assert_eq!(
        harness.send(save(0, builtin(json!([])))).await.status(),
        400
    );
    harness
        .auth_data(save(0, builtin(json!(["example.test"]))))
        .await;
    for path in paths {
        assert_eq!(harness.send(preflight(path)).await.status(), 204, "{path}");
    }
    let register_client = |uri: &str| {
        post_json(
            register,
            json!({"redirect_uris":[uri],"token_endpoint_auth_method":"none"}),
        )
    };
    assert_eq!(
        harness
            .send(register_client("https://sub.example.test/cb"))
            .await
            .status(),
        400
    );
    assert_eq!(
        harness
            .send(register_client("https://example.test/cb"))
            .await
            .status(),
        201
    );
    harness.auth_data(save(1, builtin(Value::Null))).await;
    assert_eq!(harness.send(preflight(register)).await.status(), 404);
    assert_eq!(harness.send(preflight("/mcp")).await.status(), 204);
    harness.auth_data(save(2, json!({"mode":"disabled"}))).await;
    for path in paths.into_iter().chain([
        "/oauth/authorize",
        "/api/v1/mcp/oauth/authorize-context",
        "/api/v1/mcp/oauth/authorize-decision",
    ]) {
        assert_eq!(harness.send(get(path, None)).await.status(), 404, "{path}");
        assert_eq!(
            harness.send(post_json(path, json!({}))).await.status(),
            404,
            "{path}"
        );
    }
    assert!(harness.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oidc_password_change_requires_local_proof_and_consumes_one_recovery_code() {
    let harness = Harness::with_oidc_provider();
    let (local, setup, _) = setup_with_totp(&harness).await;
    let codes = recovery_codes(&setup);
    let harness = harness.bind_oidc().await;
    let (browser, original) = harness.oidc_browser(json!({ "totpCode": codes[0] })).await;
    let replacement = "é".repeat(128); // 256 UTF-8 bytes.
    let mut payload = password_change(PASSWORD, &replacement);
    harness
        .assert_unauthorized(
            browser.post(CHANGE_PASSWORD, payload.clone()),
            "totp_required",
        )
        .await;
    payload["totpCode"] = json!(codes[0]);
    harness
        .assert_unauthorized(
            browser.post(CHANGE_PASSWORD, payload.clone()),
            "invalid_totp",
        )
        .await;
    payload["totpCode"] = json!(codes[1]);
    let mut wrong = payload.clone();
    wrong["password"] = json!("wrong passphrase");
    harness
        .assert_unauthorized(browser.post(CHANGE_PASSWORD, wrong), "invalid_credentials")
        .await;
    let status = harness
        .auth_data(get("/api/v1/auth/totp/status", Some(&local)))
        .await;
    assert_eq!(status["remainingRecoveryCodes"], 7);

    let (current, changed) = harness
        .issued_session(browser.post(CHANGE_PASSWORD, payload))
        .await;
    harness.assert_rotation(&browser, &local, &current).await;
    assert_eq!(changed["session"]["loginMethod"], "oidc");
    assert_eq!(changed["session"]["expiresAt"], original["expiresAt"]);
    assert_eq!(changed["session"]["owner"], original["owner"]);
    let status = harness
        .auth_data(get("/api/v1/auth/totp/status", Some(&current)))
        .await;
    assert_eq!(status["remainingRecoveryCodes"], 6);
    assert_eq!(
        status["recoveryCodesVersion"],
        setup["recoveryCodesVersion"]
    );
    harness
        .assert_unauthorized(
            login(json!({ "password": replacement, "totpCode": codes[1] })),
            "invalid_totp",
        )
        .await;
    let (_, signed_in) = harness
        .issued_session(login(json!({
            "password": replacement, "totpCode": codes[2],
        })))
        .await;
    assert_eq!(signed_in["loginMethod"], "local");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bound_oidc_session_can_manage_totp_with_local_verification() {
    let (harness, local) = Harness::with_bound_owner().await;
    let (browser, original) = harness.oidc_browser(json!({})).await;
    assert_eq!(browser.instance_id, local.instance_id);
    let status = harness
        .auth_data(get("/api/v1/auth/totp/status", Some(&browser)))
        .await;
    assert_eq!(status["totpEnabled"], false);
    harness
        .assert_unauthorized(
            browser.post(ENABLE_PREPARE, json!({ "password": "wrong passphrase" })),
            "invalid_credentials",
        )
        .await;
    let prepared = harness
        .auth_data(browser.post(ENABLE_PREPARE, json!({ "password": PASSWORD })))
        .await;
    let (enabled, result) = harness
        .issued_session(browser.post(
            ENABLE_COMPLETE,
            json!({
                "prepareToken": prepared["prepareToken"], "totpCode": enrollment_code(&prepared),
            }),
        ))
        .await;
    harness.assert_rotation(&browser, &local, &enabled).await;
    assert_eq!(result["session"]["loginMethod"], "oidc");
    assert_eq!(result["session"]["expiresAt"], original["expiresAt"]);
    assert_eq!(result["session"]["owner"]["totpEnabled"], true);
    harness
        .assert_unauthorized(
            enabled.post(DISABLE, json!({ "password": PASSWORD })),
            "totp_required",
        )
        .await;
    let (disabled, result) = harness
        .issued_session(enabled.post(DISABLE, proof(recovery_codes(&result)[0])))
        .await;
    assert_eq!(result["session"]["loginMethod"], "oidc");
    assert_eq!(result["session"]["owner"], original["owner"]);
    assert_eq!(disabled.instance_id, local.instance_id);
    harness.assert_signed_out(Some(&enabled)).await;

    let (local, _) = harness.issued_session(login(json!({}))).await;
    rusqlite::Connection::open(harness.data.path().join(AUTH_DB))
        .unwrap()
        .execute("DELETE FROM oidc_binding", [])
        .unwrap();
    harness.assert_signed_out(Some(&disabled)).await;
    let remaining = harness
        .auth_data(get("/api/v1/auth/session", Some(&local)))
        .await;
    assert_eq!(remaining["loginMethod"], "local");
    assert_eq!(session_instance_id(&remaining), disabled.instance_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_consent_uses_the_authenticated_owner_from_the_session() {
    let harness = Harness::configured_with(&[], seed_builtin_mcp);
    let owner = setup_owner(&harness).await;
    let redirect = "https://client.example.test/callback";
    let client = harness
        .auth_data(owner.post(
            "/api/v1/auth/mcp-oauth/clients",
            json!({ "name": "Consent test", "redirectUris": [redirect] }),
        ))
        .await;
    let resource = format!("{PUBLIC_ORIGIN}/mcp");
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", client["clientId"].as_str().unwrap())
        .append_pair("redirect_uri", redirect)
        .append_pair("response_type", "code")
        .append_pair("resource", &resource)
        .finish();
    let both_cookies = |mut request: Request<Body>| {
        let cookies = format!(
            "{}=unrelated; {}",
            mailx_server::auth::SECURE_SESSION_COOKIE_NAME,
            owner.cookie_header()
        );
        request
            .headers_mut()
            .insert(header::COOKIE, cookies.parse().unwrap());
        request
    };
    let context_uri = format!("/api/v1/mcp/oauth/authorize-context?{query}");
    let context = harness
        .auth_data(both_cookies(get(&context_uri, Some(&owner))))
        .await;
    assert_eq!(context["clientId"], client["clientId"]);
    assert_eq!(context["registrationSource"], "manual");
    assert_eq!(context["resource"], resource);
    assert!(context.get("userEmail").is_none());
    assert!(context.get("userDisplayName").is_none());
    let approve = owner.post(
        "/api/v1/mcp/oauth/authorize-decision",
        json!({
            "clientId":client["clientId"], "redirectUri":redirect, "responseType":"code",
            "scope":"openid", "resource":resource, "approve":true, "enableMcp":true,
            "consentRevision":context["consentRevision"],
        }),
    );
    let decision = harness.auth_data(both_cookies(approve)).await;
    assert!(decision["redirectTo"].as_str().unwrap().contains("code="));
    let after = harness.auth_data(get(&context_uri, Some(&owner))).await;
    assert_eq!(after["mcpEnabled"], false);
    assert!(harness.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_oidc_binding_does_not_grant_tool_access_and_owner_pat_is_revocable() {
    let (harness, registered) = Harness::with_bound_owner().await;
    let (owner, dto) = harness.issued_session(login(json!({}))).await;
    assert_eq!(owner.instance_id, registered.instance_id);
    assert_eq!(dto["loginMethod"], "local");
    assert_eq!(dto["oidcEnabled"], true);
    let settings = harness.auth_data(owner.post(GET_SETTINGS, json!({}))).await;
    assert_eq!(settings["remoteMcp"]["mode"], "disabled");
    let enable = owner.post(
        "/api/v1/rpc/instance_update_mcp",
        json!({
            "revision":settings["revision"],"remoteMcp":{"mode":"builtin","dcrAllowedHosts":null}
        }),
    );
    harness.auth_data(enable).await;

    let status = harness
        .auth_data(owner.post("/api/v1/rpc/mcp_set_enabled", json!({ "enabled": true })))
        .await;
    assert_eq!(status["state"], "running");
    let list_tools = |bearer: &str| mcp_rpc(bearer, "tools/list");
    harness
        .assert_unauthorized(list_tools("external-token"), "unauthenticated")
        .await;

    let created = harness
        .auth_data(owner.post(MCP_TOKENS, json!({ "name": "local owner" })))
        .await;
    let pat = created["token"].as_str().expect("new PAT");
    let response = harness.send(list_tools(pat)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let result = body_json(response).await;
    assert!(
        !result["result"]["tools"]
            .as_array()
            .expect("tool catalog")
            .is_empty()
    );
    let mut stream = harness
        .send(with_bearer(get("/mcp", None), pat))
        .await
        .into_body();
    assert!(
        tokio::time::timeout(Duration::from_millis(25), stream.frame())
            .await
            .is_err()
    );
    let id = created["item"]["id"].as_str().expect("PAT id");
    let revoke = write(
        "DELETE",
        &format!("{MCP_TOKENS}/{id}"),
        &owner,
        Some(&owner.csrf),
        json!({}),
    );
    assert_eq!(harness.auth_data(revoke).await["revoked"], true);
    assert!(
        tokio::time::timeout(Duration::from_secs(1), stream.frame())
            .await
            .expect("PAT revocation ends SSE")
            .is_none()
    );
    harness
        .assert_unauthorized(list_tools(pat), "unauthenticated")
        .await;
}

async fn import_picture(harness: &Harness, owner: &Session) -> String {
    use mailx_core::MailxCore;

    let source = tempfile::tempdir().unwrap();
    let eml = source.path().join("picture.eml");
    let picture = MailxCore::body_test_picture(&MailxCore::body_test_png(2, 2));
    std::fs::write(&eml, picture).unwrap();
    let folder_id = harness
        .runtime()
        .run_blocking(move |core| {
            let folder = core.create_local_folder("Pictures", None)?;
            core.import_local_messages(&folder.id, &[eml])?;
            Ok(folder.id)
        })
        .await
        .unwrap();
    let listed = harness
        .auth_data(owner.post(
            "/api/v1/rpc/emails_list",
            json!({"query": {"folderId": folder_id}}),
        ))
        .await;
    listed["items"][0]["id"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_closes_streams_and_revokes_documents_but_preserves_the_session_on_restart() {
    let harness = Harness::configured(&[]);
    let owner = setup_owner(&harness).await;
    let session = harness
        .auth_data(get("/api/v1/auth/session", Some(&owner)))
        .await;
    let id = import_picture(&harness, &owner).await;
    let prepare = || owner.post(&format!("/api/v1/emails/{id}/body/prepare"), json!({}));
    let prepared = harness.auth_data(prepare()).await;
    let token = prepared["documentToken"].as_str().unwrap();
    let document = format!("/body/{id}/{token}");
    let store = Arc::clone(&harness.runtime().body_store);
    assert_eq!(
        harness.send(get(&document, None)).await.status(),
        StatusCode::OK
    );
    assert!(store.body_delivered(&id, token).unwrap());
    let mut events = harness.open_events(&owner, None).await;

    harness.state.begin_shutdown();
    let next = tokio::time::timeout(Duration::from_secs(2), events.frame())
        .await
        .expect("shutdown closes the browser stream");
    assert!(next.is_none());
    drop(events);
    assert!(store.body_delivered(&id, token).is_err());
    drop(store);
    harness.assert_mailbox_unavailable(&owner).await;
    assert_eq!(
        harness.send(get(&document, None)).await.status(),
        StatusCode::NOT_FOUND
    );
    let stopping = harness.assert_startup_snapshot(&owner).await;
    assert_eq!(stopping["canRetry"], false);
    assert_eq!(
        harness.auth_data(owner.post(RETRY, json!({}))).await,
        stopping
    );

    let (data, config) = harness.stop().await;
    let reopened = Harness::open(data, config);
    wait_for_ready(&reopened.app).await;
    let resumed = reopened
        .auth_data(get("/api/v1/auth/session", Some(&owner)))
        .await;
    assert_eq!(session_instance_id(&resumed), owner.instance_id);
    assert_eq!(resumed["owner"], session["owner"]);
    assert_eq!(resumed["loginMethod"], session["loginMethod"]);
    assert_eq!(resumed["expiresAt"], session["expiresAt"]);
    drop(reopened.open_events(&owner, Some("1")).await);
    assert_eq!(
        reopened.send(get(&document, None)).await.status(),
        StatusCode::NOT_FOUND
    );
    let fresh = reopened.auth_data(prepare()).await;
    let new_token = fresh["documentToken"].as_str().unwrap();
    assert!(new_token != token);
    let response = reopened
        .send(get(&format!("/body/{id}/{new_token}"), None))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(reopened.state.shutdown().await);
}

#[tokio::test]
async fn healthcheck_uses_the_main_bind_file_only() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new().route(
        "/api/v1/healthz",
        axum::routing::get(|| async { StatusCode::OK }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let dir = tempfile::tempdir().unwrap();
        let bind = dir.path().join("bind");
        let mut probe = std::process::Command::new(env!("CARGO_BIN_EXE_mailx-server"));
        probe
            .arg("healthcheck")
            .env("MAILX_BIND", "127.0.0.1:0")
            .env("MAILX_BIND_FILE", &bind)
            .env("MAILX_MASTER_KEY_FILE", dir.path().join("missing"));
        std::fs::write(&bind, format!(" 0.0.0.0:{port}\n")).unwrap();
        assert!(probe.status().unwrap().success());
        std::fs::write(&bind, "invalid").unwrap();
        assert!(!probe.status().unwrap().success());
    })
    .await
    .unwrap();
    server.abort();
}

async fn reset_owner(data_dir: &Path, master_key: Option<String>) -> std::process::ExitStatus {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_mailx-server"));
    command
        .env_clear()
        // A successful reset prints fresh owner credentials to stdout.
        .stdout(std::process::Stdio::null())
        .args(["reset-owner", "--data-dir"])
        .arg(data_dir)
        .args(["--email", "new@example.test"]);
    if let Some(key) = &master_key {
        command.env("MAILX_MASTER_KEY", key);
    }
    let output = tokio::task::spawn_blocking(move || {
        // WAL preflight needs a writable directory even with a cleared environment.
        let temp_dir = tempfile::tempdir().expect("create reset-owner temporary directory");
        for name in ["TMP", "TEMP", "TMPDIR"] {
            command.env(name, temp_dir.path());
        }
        command.output().expect("run reset-owner")
    })
    .await
    .unwrap();
    if !output.status.success() {
        let mut stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if let Some(key) = master_key {
            stderr = stderr.replace(&key, "[redacted]");
        }
        eprintln!("reset-owner stderr: {}", stderr.trim_end());
    }
    output.status
}

// Include empty directories and every file, without retaining keys or database bytes in failures.
fn instance_snapshot(root: &Path) -> BTreeMap<PathBuf, Option<[u8; 32]>> {
    let mut snapshot = BTreeMap::new();
    let mut directories = vec![root.to_owned()];
    while let Some(dir) = directories.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            let digest = if kind.is_dir() {
                directories.push(path.clone());
                None
            } else {
                assert!(kind.is_file());
                Some(Sha256::digest(std::fs::read(&path).unwrap()).into())
            };
            snapshot.insert(path, digest);
        }
    }
    snapshot
}

async fn assert_reset_rejected(root: &Path, key: Option<String>) {
    let before = instance_snapshot(root);
    let status = reset_owner(root, key).await;
    assert_eq!(
        status.code(),
        Some(1),
        "reset-owner must reject this instance"
    );
    assert_eq!(instance_snapshot(root), before);
}

async fn assert_instance_rejected(root: &Path, key: Option<String>) -> String {
    let before = instance_snapshot(root);
    let config = ServerConfig::from_lookup(|name| match name {
        "MAILX_DATA_DIR" => Some(root.to_string_lossy().into_owned()),
        "MAILX_MASTER_KEY" => key.clone(),
        _ => None,
    })
    .unwrap();
    let error = AppState::new(config)
        .err()
        .expect("server must reject this instance");
    assert_eq!(instance_snapshot(root), before);
    assert_reset_rejected(root, key).await;
    error
}

#[tokio::test]
async fn reset_owner_requires_an_existing_registered_instance() {
    let data = instance_dir();
    assert_reset_rejected(data.path(), None).await;
    let config = ServerConfig::from_lookup(|name| {
        (name == "MAILX_DATA_DIR").then(|| data.path().to_string_lossy().into_owned())
    })
    .unwrap();
    let (data, _) = Harness::open(data, config).stop().await;
    assert!(data.path().join("auth/master.key").is_file());
    assert_reset_rejected(data.path(), None).await;
    std::fs::remove_file(data.path().join("auth/master.key")).unwrap();
    let missing = assert_instance_rejected(data.path(), None).await;
    assert!(missing.contains("auth/master.key"), "{missing}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_and_reset_reject_a_missing_or_foreign_database_after_the_mailbox_has_opened() {
    let harness = Harness::configured(&[]);
    let owner = setup_owner(&harness).await;
    let id = import_picture(&harness, &owner).await;
    let (data, config) = harness.stop().await;
    let database = mail_database(data.path(), owner.instance_id);
    let backup = tempfile::tempdir().unwrap();
    let saved = backup.path().join(database.file_name().unwrap());
    std::fs::rename(&database, &saved).unwrap();
    let error = assert_instance_rejected(data.path(), Some("ab".repeat(32))).await;
    assert!(
        error.contains(&mailx_core::bound_database_name(owner.instance_id)),
        "{error}"
    );
    assert!(!database.exists());

    let other = Harness::new();
    let other_owner = setup_owner(&other).await;
    let (other, _) = other.stop().await;
    std::fs::copy(
        mail_database(other.path(), other_owner.instance_id),
        &database,
    )
    .unwrap();
    let error = assert_instance_rejected(data.path(), Some("ab".repeat(32))).await;
    assert!(error.contains("Unpaired mail/mailx-"), "{error}");
    rusqlite::Connection::open(data.path().join(AUTH_DB))
        .unwrap()
        .execute("UPDATE instance SET setup_state = 'registered'", [])
        .unwrap();
    let error = assert_instance_rejected(data.path(), Some("ab".repeat(32))).await;
    assert!(error.contains("Unpaired mail/mailx-"), "{error}");
    std::fs::remove_file(&database).unwrap();

    std::fs::rename(saved, database).unwrap();
    let reopened = Harness::open(data, config);
    wait_for_ready(&reopened.app).await;
    let prepared = reopened
        .auth_data(owner.post(&format!("/api/v1/emails/{id}/body/prepare"), json!({})))
        .await;
    let token = prepared["documentToken"].as_str().unwrap();
    let document = format!("/body/{id}/{token}");
    let part = format!("{document}/part/picture%40example.invalid");
    for path in [document, part] {
        let response = reopened.send(get(&path, None)).await;
        assert_eq!(response.status(), StatusCode::OK);
    }
    assert!(reopened.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_and_reset_reject_unpaired_keys_and_damaged_vaults_without_writes() {
    let harness = Harness::new();
    setup_owner(&harness).await;
    let (data, _) = harness.stop().await;
    let wrong = assert_instance_rejected(data.path(), Some("cd".repeat(32))).await;
    assert!(wrong.contains("Master key mismatch"), "{wrong}");
    let missing = assert_instance_rejected(data.path(), None).await;
    assert!(missing.contains("auth/master.key"), "{missing}");
    std::fs::write(data.path().join("mail/vault.enc"), b"truncated").unwrap();
    let damaged = assert_instance_rejected(data.path(), Some("ab".repeat(32))).await;
    assert!(damaged.contains("mail/vault.enc"), "{damaged}");
}

#[tokio::test]
async fn startup_and_reset_leave_unrecognized_data_directories_intact() {
    let data = instance_dir();
    std::fs::write(data.path().join("other.db"), b"unrelated").unwrap();
    let error = assert_instance_rejected(data.path(), None).await;
    assert!(error.contains("other.db"), "{error}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_and_reset_reject_a_link_to_another_instance() {
    let harness = Harness::new();
    setup_owner(&harness).await;
    let (data, _) = harness.stop().await;
    let outside = instance_dir();
    let link = outside.path().join("instance");
    std::os::unix::fs::symlink(data.path(), &link).unwrap();
    let error = assert_instance_rejected(&link, Some("ab".repeat(32))).await;
    assert!(error.contains("link"), "{error}");
    assert!(link.is_symlink());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_authority_different_scheme_supports_originless_body_requests() {
    let harness = Harness::configured(&[("MAILX_BODY_ORIGIN", "https://127.0.0.1:8080")]);
    let owner = setup_owner(&harness).await;
    let id = import_picture(&harness, &owner).await;
    let mut request = owner.post(&format!("/api/v1/emails/{id}/body/prepare"), json!({}));
    request.headers_mut().remove(header::ORIGIN);
    request
        .headers_mut()
        .insert("sec-fetch-site", "same-origin".parse().unwrap());
    let prepared = harness.auth_data(request).await;
    let token = prepared["documentToken"].as_str().unwrap();
    let response = mailx_server::body_server::router(Arc::clone(&harness.state))
        .oneshot(get(&format!("/body/{id}/{token}"), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let csp = response.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(
        csp.contains(&format!("frame-ancestors {PUBLIC_ORIGIN}")),
        "{csp}"
    );
    assert!(harness.state.shutdown().await);
}

#[tokio::test]
async fn automatic_access_rejects_the_body_origin_behind_an_unknown_proxy() {
    const BODY: &str = "https://body.example.test";
    let harness = Harness::configured(&[("MAILX_BODY_ORIGIN", BODY)]);
    for evidence in [header::ORIGIN, header::REFERER] {
        let mut request = at_origin(get("/api/v1/auth/session", None), BODY);
        request
            .extensions_mut()
            .remove::<axum::extract::ConnectInfo<std::net::SocketAddr>>();
        request.headers_mut().remove(header::ORIGIN);
        request
            .headers_mut()
            .insert(evidence, BODY.parse().unwrap());
        assert_eq!(harness.send(request).await.status(), StatusCode::FORBIDDEN);
    }
    assert!(harness.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_reset_invalidates_cached_body_grants_on_both_listeners() {
    for separate_body in [false, true] {
        let harness = if separate_body {
            Harness::new()
        } else {
            Harness::configured(&[])
        };
        let owner = setup_owner(&harness).await;
        let (browser, _) = harness.issued_session(login(json!({}))).await;
        let config = &harness.state.config;
        assert_eq!(config.separate_body_listener, separate_body);
        let id = import_picture(&harness, &owner).await;
        let prepared = harness
            .auth_data(owner.post(&format!("/api/v1/emails/{id}/body/prepare"), json!({})))
            .await;
        let token = prepared["documentToken"].as_str().unwrap();
        let app = if separate_body {
            mailx_server::body_server::router(Arc::clone(&harness.state))
        } else {
            harness.app.clone()
        };
        let document = format!("/body/{id}/{token}");
        let part = format!("{document}/part/picture%40example.invalid");
        for path in [&document, &part] {
            let response = app.clone().oneshot(get(path, None)).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            if path == &document {
                let csp = response.headers()[header::CONTENT_SECURITY_POLICY]
                    .to_str()
                    .unwrap();
                let ancestor = if separate_body {
                    PUBLIC_ORIGIN
                } else {
                    "'self'"
                };
                assert!(
                    csp.contains(&format!("frame-ancestors {ancestor}")),
                    "{csp}"
                );
            }
        }
        let reset = reset_owner(&config.data_dir, Some("ab".repeat(32))).await;
        assert!(reset.success(), "reset-owner exited with {reset}");
        // Exercise each entry point first, before the rejected grant is evicted.
        let paths = if separate_body {
            [part, document]
        } else {
            [document, part]
        };
        for path in paths {
            let response = app.clone().oneshot(get(&path, None)).await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert!(
                response
                    .headers()
                    .contains_key(header::CONTENT_SECURITY_POLICY)
            );
            assert!(!response.headers().contains_key(header::SET_COOKIE));
        }
        harness.assert_signed_out(Some(&owner)).await;
        harness.assert_signed_out(Some(&browser)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn body_origin_keeps_its_isolation_headers_for_unknown_tokens() {
    let harness = Harness::new();
    let body_app = mailx_server::body_server::router(Arc::clone(&harness.state));

    let health = body_app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .expect("request builds"),
        )
        .await
        .expect("body router answers");
    assert_eq!(health.status(), StatusCode::OK);

    let unknown = body_app
        .oneshot(
            Request::builder()
                .uri(format!("/body/{}/{}", Uuid::new_v4(), "0".repeat(64)))
                .body(Body::empty())
                .expect("request builds"),
        )
        .await
        .expect("body router answers");
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        unknown
            .headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff"),
        "even a miss is served by the hardened body origin"
    );
    assert_eq!(
        unknown
            .headers()
            .get(header::REFERRER_POLICY)
            .and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    let csp = unknown
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .and_then(|v| v.to_str().ok())
        .expect("CSP is always set");
    assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
    assert!(csp.contains("sandbox"), "{csp}");
    assert!(csp.contains("script-src 'none'"), "{csp}");
}

/// The auth store keeps one SQLite connection behind a mutex and spends real
/// time in Argon2id; calling it straight from a handler would block an async
/// worker and queue every other auth request behind the connection lock. All
/// handlers must go through `AppState::run_auth` (which uses `spawn_blocking`),
/// so this fails if a new call site reaches the store directly.
///
/// Matching ignores whitespace and line breaks on purpose: rustfmt writes
/// `state` / `.auth` / `.method(..)` on separate lines, and a per-line
/// substring check would stay green while every real call slipped through.
#[test]
fn handlers_do_not_call_the_auth_store_directly() {
    fn code_before_tests(source: &str) -> &str {
        // Test modules are last in every file here; a `#[cfg(test)]` helper
        // elsewhere stays scanned, which errs on the side of catching more.
        match source.rfind("\n#[cfg(test)]") {
            Some(index) => &source[..index],
            None => source,
        }
    }

    fn visit(dir: &std::path::Path, offenders: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("source directory is readable") {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                visit(&path, offenders);
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if name == "state.rs" {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("source file is readable");
            let code = code_before_tests(&source);
            let compact: String = code
                .lines()
                .map(|line| line.split("//").next().unwrap_or(""))
                .collect::<String>()
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            if reaches_store(&compact) {
                offenders.push(path.display().to_string());
            }
        }
    }

    /// Whether the compacted code references the private `auth` store field.
    /// Any `state.auth` or `self.auth` outside `state.rs` (including `&state.auth`
    /// or `Arc::clone(&state.auth)`) is rejected unless followed by an identifier
    /// character (such as `auth_dir`).
    fn reaches_store(code: &str) -> bool {
        for owner in ["state.auth", "self.auth"] {
            let mut from = 0;
            while let Some(index) = code[from..].find(owner) {
                let at = from + index + owner.len();
                let continues_ident = code[at..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
                if !continues_ident {
                    return true;
                }
                from = at;
            }
        }
        false
    }

    let mut offenders = Vec::new();
    visit(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut offenders,
    );
    assert!(
        offenders.is_empty(),
        "auth store calls must go through AppState::run_auth:\n{}",
        offenders.join("\n")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oidc_callback_only_clears_tx_cookie_when_bound_state_is_consumed() {
    let (harness, owner) = Harness::with_bound_owner().await;
    let db = rusqlite::Connection::open(harness.data.path().join(AUTH_DB)).unwrap();
    let seed = |state: &str, browser: &str| {
        db.execute("INSERT INTO oidc_tx_states(state_hash, nonce, code_verifier, return_to, browser_hash, expires_at, created_at)
                    VALUES (?1, 'nonce', 'verifier', '/', ?2, unixepoch() + 300, unixepoch())", [mailx_server::auth::sha256_hex(state), mailx_server::auth::sha256_hex(browser)]).unwrap();
    };
    let consumed = |state: &str| {
        db.query_row(
            "SELECT consumed_at IS NOT NULL FROM oidc_tx_states WHERE state_hash = ?1",
            [mailx_server::auth::sha256_hex(state)],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    };

    let send_callback = |uri: &str, cookie: Option<&str>| {
        let mut request = get(uri, None);
        if let Some(value) = cookie {
            request
                .headers_mut()
                .insert(header::COOKIE, value.parse().unwrap());
        }
        harness.send(request)
    };
    let clears_oidc_tx_cookie = |response: &Response| {
        response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .any(|v| {
                v.to_str()
                    .is_ok_and(|raw| raw.starts_with("mailx_oidc_tx_") && raw.contains("Max-Age=0"))
            })
    };

    seed("st-live", "browser-tok-live");

    // 1. Unbound link-preview request (no cookie) must neither burn state nor clear tx cookie.
    let preview = send_callback(
        "/api/v1/auth/oidc/callback?code=preview&state=st-live",
        None,
    )
    .await;
    assert_eq!(preview.status(), StatusCode::FOUND);
    assert!(!clears_oidc_tx_cookie(&preview));

    // 2. Same-browser empty-code callback carrying the live tx cookie must not wipe the cookie.
    let live_cookie = format!(
        "{}=browser-tok-live",
        mailx_server::auth::oidc_tx_cookie_name("st-live")
    );
    let empty_code = send_callback(
        "/api/v1/auth/oidc/callback?code=&state=st-live",
        Some(&live_cookie),
    )
    .await;
    assert_eq!(empty_code.status(), StatusCode::FOUND);
    assert!(!clears_oidc_tx_cookie(&empty_code));

    // 3. Same-browser stale-tab or forged-state callback / error redirect must not wipe live cookie.
    let stale_tab = send_callback(
        "/api/v1/auth/oidc/callback?code=abc&state=st-other",
        Some(&live_cookie),
    )
    .await;
    assert_eq!(stale_tab.status(), StatusCode::FOUND);
    assert!(!clears_oidc_tx_cookie(&stale_tab));

    let forged_err = send_callback(
        "/api/v1/auth/oidc/callback?error=access_denied&state=st-other",
        Some(&live_cookie),
    )
    .await;
    assert_eq!(forged_err.status(), StatusCode::FOUND);
    assert!(!clears_oidc_tx_cookie(&forged_err));

    let wrong_cookie = format!(
        "{}=wrong",
        mailx_server::auth::oidc_tx_cookie_name("st-live")
    );
    let wrong_cookie_err = send_callback(
        "/api/v1/auth/oidc/callback?error=access_denied&state=st-live",
        Some(&wrong_cookie),
    )
    .await;
    assert_eq!(wrong_cookie_err.status(), StatusCode::FOUND);
    assert!(!clears_oidc_tx_cookie(&wrong_cookie_err));

    // 4. Legitimate initiating browser with matching cookie and non-empty code consumes `st-live`
    // and clears its own cookie even when discovery against 127.0.0.1:1 fails.
    let consumed_resp = send_callback(
        "/api/v1/auth/oidc/callback?code=real-code&state=st-live",
        Some(&live_cookie),
    )
    .await;
    assert_eq!(consumed_resp.status(), StatusCode::FOUND);
    assert_eq!(
        consumed_resp.headers()[header::LOCATION],
        "/?auth_error=oidc_verification_failed"
    );
    assert!(clears_oidc_tx_cookie(&consumed_resp));
    assert_eq!(
        consumed_resp
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .count(),
        1
    );
    assert!(consumed("st-live"));

    // 5. Upstream IdP error callback carrying the matching cookie consumes the bound state and
    // clears only its own cookie, leaving the tab that started later intact.
    seed("st-err", "browser-tok-err");
    let err_cookie = format!(
        "{}=browser-tok-err",
        mailx_server::auth::oidc_tx_cookie_name("st-err")
    );
    let err_cookie = format!("{live_cookie}; {err_cookie}");
    let matching_err = send_callback(
        "/api/v1/auth/oidc/callback?error=access_denied&state=st-err",
        Some(&err_cookie),
    )
    .await;
    assert_eq!(matching_err.status(), StatusCode::FOUND);
    assert!(clears_oidc_tx_cookie(&matching_err));
    let cleared = matching_err.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cleared.starts_with(&format!(
        "{}=;",
        mailx_server::auth::oidc_tx_cookie_name("st-err")
    )));
    assert!(!cleared.contains(&mailx_server::auth::oidc_tx_cookie_name("st-live")));
    assert!(consumed("st-err"));

    // Provider outages and cancellation are distinct from an identity mismatch.
    for (name, query, failures) in [
        ("provider", "error=server_error", 0),
        ("temporary", "error=temporarily_unavailable", 0),
        ("mismatch", "code=valid&iss=wrong", 1),
    ] {
        seed(name, "test-browser");
        let cookie = format!(
            "{}=test-browser",
            mailx_server::auth::oidc_tx_cookie_name(name)
        );
        let response = send_callback(
            &format!("/api/v1/auth/oidc/callback?state={name}&{query}"),
            Some(&cookie),
        )
        .await;
        assert!(consumed(name));
        assert!(clears_oidc_tx_cookie(&response));
        assert_eq!(
            response.headers()[header::LOCATION],
            "/?auth_error=oidc_verification_failed"
        );
        let history = harness
            .auth_data(get("/api/v1/auth/login-history?method=oidc", Some(&owner)))
            .await;
        assert_eq!(history["failedLastWeek"], failures);
        assert_eq!(history["events"].as_array().unwrap().len(), failures);
    }
}

#[tokio::test]
async fn static_routes_emit_tiered_cache_control_headers() {
    let data = instance_dir();
    let static_dir = tempfile::tempdir().expect("temp static dir");
    let assets_dir = static_dir.path().join("assets");
    std::fs::create_dir_all(&assets_dir).expect("assets dir");
    std::fs::write(
        static_dir.path().join("index.html"),
        "<!doctype html><html><head><title>MailX</title></head><body><div id=\"root\"></div></body></html>",
    )
    .expect("index.html");
    std::fs::write(assets_dir.join("index-deadbeef.js"), "console.log(1);\n").expect("hashed js");
    std::fs::write(static_dir.path().join("boot.css"), "html{height:100%}\n").expect("boot.css");

    let data_dir = data.path().to_string_lossy().into_owned();
    let static_path = static_dir.path().to_string_lossy().into_owned();
    let config = ServerConfig::from_lookup(|key| {
        let value = match key {
            "MAILX_DATA_DIR" => data_dir.clone(),
            "MAILX_STATIC_DIR" => static_path.clone(),
            "MAILX_MASTER_KEY" => "ab".repeat(32),
            "MAILX_BODY_ORIGIN" => BODY_ORIGIN.to_owned(),
            _ => return None,
        };
        Some(value)
    })
    .expect("static cache test config is valid");
    seed_builtin_mcp(&config);
    let state = AppState::new(config).expect("app state opens");
    let app = mailx_server::api::router(Arc::clone(&state));

    let cache_control = |resp: &Response| {
        resp.headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };

    // 1. SPA HTML entrypoints (`/`, `/index.html`, `/oauth/authorize`) must force revalidation,
    // including on conditional `304 Not Modified` responses.
    let root = app.clone().oneshot(get("/", None)).await.unwrap();
    assert_eq!(root.status(), StatusCode::OK);
    assert_eq!(cache_control(&root).as_deref(), Some("no-cache"));
    let root_last_mod = root
        .headers()
        .get(header::LAST_MODIFIED)
        .expect("ServeDir sets Last-Modified")
        .clone();
    let root_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/")
                .header(header::IF_MODIFIED_SINCE, root_last_mod)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(root_304.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(cache_control(&root_304).as_deref(), Some("no-cache"));

    let consent = app
        .clone()
        .oneshot(get("/oauth/authorize?client_id=test", None))
        .await
        .unwrap();
    assert_eq!(consent.status(), StatusCode::OK);
    assert_eq!(cache_control(&consent).as_deref(), Some("no-cache"));

    // 2. Content-hashed Vite bundles under `/assets/*` are immutable for 1 year, while a missing
    // chunk under `/assets/*` that falls back to `index.html` must never be cached as immutable.
    let hashed = app
        .clone()
        .oneshot(get("/assets/index-deadbeef.js", None))
        .await
        .unwrap();
    assert_eq!(hashed.status(), StatusCode::OK);
    assert_eq!(
        cache_control(&hashed).as_deref(),
        Some("public, max-age=31536000, immutable")
    );
    let hashed_last_mod = hashed
        .headers()
        .get(header::LAST_MODIFIED)
        .expect("Last-Modified on hashed asset")
        .clone();
    let hashed_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/assets/index-deadbeef.js")
                .header(header::IF_MODIFIED_SINCE, hashed_last_mod)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(hashed_304.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(
        cache_control(&hashed_304).as_deref(),
        Some("public, max-age=31536000, immutable")
    );

    let missing_chunk = app
        .clone()
        .oneshot(get("/assets/obsolete-chunk.js", None))
        .await
        .unwrap();
    assert_eq!(missing_chunk.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        cache_control(&missing_chunk).as_deref(),
        Some("no-cache"),
        "missing /assets/* fallback HTML must never receive immutable caching"
    );

    // 3. Unhashed root static assets (`/boot.css`, icons, manifest) use bounded public caching,
    // and API endpoints retain `no-store`.
    let boot_css = app.clone().oneshot(get("/boot.css", None)).await.unwrap();
    assert_eq!(boot_css.status(), StatusCode::OK);
    assert_eq!(
        cache_control(&boot_css).as_deref(),
        Some("public, max-age=3600, stale-while-revalidate=86400")
    );

    let worker = "/mailx-push.js";
    let missing = app.clone().oneshot(get(worker, None)).await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert!(
        !missing
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|mime| mime.as_bytes().starts_with(b"text/html"))
    );
    std::fs::write(
        static_dir.path().join("mailx-push.js"),
        "self.onpush = () => {};",
    )
    .unwrap();
    let script = app.clone().oneshot(get(worker, None)).await.unwrap();
    assert_eq!(script.status(), StatusCode::OK);
    assert!(
        script.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .contains("javascript")
    );
    assert_eq!(cache_control(&script).as_deref(), Some("no-cache"));

    let health = app.oneshot(get("/api/v1/healthz", None)).await.unwrap();
    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(cache_control(&health).as_deref(), Some("no-store"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn zero_config_single_port_auto_key_opaque_sandbox_two_step_setup_and_dynamic_origin() {
    let data = instance_dir();
    let data_dir = data.path().to_string_lossy().into_owned();

    // Start with only a data directory.
    let config =
        ServerConfig::from_lookup(|key| (key == "MAILX_DATA_DIR").then(|| data_dir.clone()))
            .expect("zero-config server configuration succeeds");
    assert!(!config.separate_body_listener);
    assert!(config.body_origin.is_empty());

    let state = AppState::new(config).expect("app state opens");
    assert!(state.public_origin().is_empty());
    assert!(data.path().join("auth/master.key").is_file());
    assert!(data.path().join(AUTH_DB).is_file());
    let app = mailx_server::api::router(Arc::clone(&state));

    // 1. Single-port `/body/*` is mounted on the main router with opaque `sandbox` (no `allow-same-origin`).
    let body_miss = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/body/{}/{}", Uuid::new_v4(), "0".repeat(64)))
                .header(header::HOST, "192.168.1.50:8080")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_miss.status(), StatusCode::NOT_FOUND);
    let csp = body_miss
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .and_then(|v| v.to_str().ok())
        .expect("CSP is present on single-port body route");
    assert!(csp.contains("script-src 'none'"), "{csp}");
    assert!(csp.contains("frame-ancestors 'self'"), "{csp}");
    assert!(csp.ends_with("; sandbox"), "{csp}");
    assert!(!csp.contains("allow-same-origin"), "{csp}");
    assert!(
        csp.contains("img-src https://192.168.1.50:8080 http://192.168.1.50:8080 data: blob:"),
        "{csp}"
    );

    // 2. The account is created only after the authenticator is verified.
    let prepare_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/local/setup/prepare")
                .header(header::HOST, "192.168.1.50:8080")
                .header(header::ORIGIN, "http://192.168.1.50:8080")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "nas-admin@example.com",
                        "displayName": "NAS Admin",
                        "password": "StrongPassword!123",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(prepare_resp.status(), StatusCode::OK);
    assert!(!state.run_auth(|auth| auth.has_owner()).await.unwrap());
    let prepare_json = body_json(prepare_resp).await;
    let prepare_token = prepare_json["data"]["prepareToken"]
        .as_str()
        .unwrap()
        .to_owned();

    // An invalid code leaves setup open for another attempt.
    let wrong_totp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/local/setup/complete")
                .header(header::HOST, "192.168.1.50:8080")
                .header(header::ORIGIN, "http://192.168.1.50:8080")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "prepareToken": prepare_token,
                        "totpCode": "invalid",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_totp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(&body_json(wrong_totp).await), "invalid_totp");
    assert!(!state.run_auth(|auth| auth.has_owner()).await.unwrap());

    // A valid code completes setup and sets the Path=/api cookie.
    let valid_code = enrollment_code(&prepare_json["data"]);
    let complete_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/local/setup/complete")
                .header(header::HOST, "192.168.1.50:8080")
                .header(header::ORIGIN, "http://192.168.1.50:8080")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "prepareToken": prepare_token,
                        "totpCode": valid_code,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(complete_resp.status(), StatusCode::OK);
    let set_cookie = session_cookie(&complete_resp);
    assert!(
        !set_cookie.contains("Secure"),
        "LAN HTTP login omits Secure flag"
    );
    assert!(state.run_auth(|auth| auth.has_owner()).await.unwrap());

    let cookie = cookie_from(&complete_resp);
    let complete_json = body_json(complete_resp).await;
    assert_setup_result(&complete_json["data"], true);
    let registered = &complete_json["data"]["session"];
    assert_eq!(registered["loginMethod"], "local");
    assert_eq!(
        registered["owner"],
        json!({
            "email": "nas-admin@example.com", "displayName": "NAS Admin", "totpEnabled": true
        })
    );
    assert_eq!(complete_json["data"]["session"]["bodyOrigin"], "");
    wait_for_ready(&app).await;

    // 3. Zero-config dynamic Origin checks:
    // - Same-Host HTTPS reverse-proxy / FN Connect origin succeeds.
    let mut https = at_origin(
        post_json(
            LOGIN,
            json!({
                "email": "nas-admin@example.com",
                "password": "StrongPassword!123",
                "totpCode":complete_json["data"]["recoveryCodes"][0]
            }),
        ),
        "https://my-nas.fnid.5ddd.com",
    );
    https.headers_mut().insert(
        header::COOKIE,
        format!("mailx_web_session={cookie}").parse().unwrap(),
    );
    let secure_login = app.clone().oneshot(https).await.unwrap();
    assert_eq!(secure_login.status(), StatusCode::OK);
    assert!(session_cookie(&secure_login).starts_with("__Secure-mailx_web_session="));
    let original = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/session")
                .header(header::HOST, "192.168.1.50:8080")
                .header(header::COOKIE, format!("mailx_web_session={cookie}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_json(original).await["data"]["authenticated"], true);
    // A signed-out HTTPS tab can still send the HTTP site's valid cookie.
    for (referer, authenticated) in [
        ("https://my-nas.fnid.5ddd.com/inbox", false),
        ("http://my-nas.fnid.5ddd.com/inbox", true),
        ("https://other.example.com/", true),
    ] {
        let req = Request::builder()
            .uri("/api/v1/auth/session")
            .header(header::HOST, "my-nas.fnid.5ddd.com")
            .header(header::REFERER, referer)
            .header(header::COOKIE, format!("mailx_web_session={cookie}"))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            body_json(response).await["data"]["authenticated"],
            authenticated
        );
    }
    let both = format!(
        "mailx_web_session={cookie}; {}",
        session_cookie(&secure_login).split_once(';').unwrap().0
    );
    let cookie = cookie_from(&secure_login);
    let csrf = body_json(secure_login).await["data"]["csrfToken"]
        .as_str()
        .unwrap()
        .to_owned();
    // Automatic origin with an unconfigured HTTPS proxy: both cookie names
    // arrive on GET and POST. Only a loopback browser also sends both on HTTP.
    for (referer, expected) in [
        (None, csrf.as_str()),
        (Some("https://my-nas.fnid.5ddd.com/"), csrf.as_str()),
        (
            Some("http://my-nas.fnid.5ddd.com/"),
            registered["csrfToken"].as_str().unwrap(),
        ),
    ] {
        let mut req = Request::builder()
            .uri("/api/v1/auth/session")
            .header(header::HOST, "my-nas.fnid.5ddd.com")
            .header(header::COOKIE, &both);
        if let Some(referer) = referer {
            req = req.header(header::REFERER, referer);
        }
        let response = app
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(body_json(response).await["data"]["csrfToken"], expected);
    }
    let fn_connect_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri("/api/v1/settings")
                .header(header::HOST, "my-nas.fnid.5ddd.com")
                .header(header::ORIGIN, "https://my-nas.fnid.5ddd.com")
                .header(header::COOKIE, &both)
                .header("x-csrf-token", &csrf)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fn_connect_ok.status(), StatusCode::OK);

    // - Cross-site origin and opaque iframe `Origin: null` are both rejected with 403 csrf_invalid.
    for bad_origin in ["https://evil.example", "null"] {
        let rejected = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/v1/settings")
                    .header(header::HOST, "my-nas.fnid.5ddd.com")
                    .header(header::ORIGIN, bad_origin)
                    .header(
                        header::COOKIE,
                        format!("__Secure-mailx_web_session={cookie}"),
                    )
                    .header("x-csrf-token", &csrf)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rejected.status(), StatusCode::FORBIDDEN, "{bad_origin}");
        assert_eq!(error_code(&body_json(rejected).await), "csrf_invalid");
    }

    // Logout expires the API session cookie using the HTTPS origin.
    let logout = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/logout")
                .header(header::HOST, "my-nas.fnid.5ddd.com")
                .header(header::ORIGIN, "https://my-nas.fnid.5ddd.com")
                .header(
                    header::COOKIE,
                    format!("__Secure-mailx_web_session={cookie}"),
                )
                .header("x-csrf-token", &csrf)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout.status(), StatusCode::OK);
    let cleared = session_cookie(&logout);
    assert!(cleared.starts_with("__Secure-mailx_web_session=;"));
    assert!(cleared.split(';').any(|attr| attr.trim() == "Max-Age=0"));
    assert!(cleared.split(';').any(|attr| attr.trim() == "Secure"));
    let signed_out = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/session")
                .header(header::HOST, "my-nas.fnid.5ddd.com")
                .header(
                    header::COOKIE,
                    format!("__Secure-mailx_web_session={cookie}"),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(signed_out.status(), StatusCode::OK);
    assert_anonymous_session(&body_json(signed_out).await["data"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn declarative_web_branding_serves_fingerprinted_custom_assets_manifest_and_totp_issuer() {
    for (k, v, has_dir) in [
        ("MAILX_CUSTOM_ICON_URL", "/assets/logo.png", true),
        ("MAILX_CUSTOM_ICON_URL", "/custom/../secret.png", true),
        ("MAILX_CUSTOM_ICON_URL", "/custom/logo.png?x=1", true),
        ("MAILX_CUSTOM_ICON_URL", "/custom/logo.png", false),
        ("MAILX_CUSTOM_ICON_URL", "/custom/evil.html", true),
        ("MAILX_CUSTOM_ICON_URL", "/custom/script.js", true),
        ("MAILX_BRAND_NAME", "Acme\nInjected", true),
    ] {
        let (d, c) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let res = ServerConfig::from_lookup(|key| match key {
            "MAILX_DATA_DIR" => Some(d.path().to_string_lossy().into_owned()),
            "MAILX_CUSTOM_STATIC_DIR" if has_dir => Some(c.path().to_string_lossy().into_owned()),
            _ if key == k => Some(v.to_owned()),
            _ => None,
        });
        assert!(res.is_err(), "{k}={v}");
    }

    let (data, static_dir, custom_dir) = (
        instance_dir(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    std::fs::write(
        static_dir.path().join("index.html"),
        "<!doctype html><html><head><link rel=\"icon\" type=\"image/x-icon\" href=\"/favicon.ico\" /><link rel=\"icon\" type=\"image/svg+xml\" sizes=\"any\" href=\"/favicon.svg\" /><link rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"/apple-touch-icon.png\" /><link rel=\"mask-icon\" href=\"/safari-pinned-tab.svg\" color=\"#000000\" /><title>MailX</title></head><body><img src=\"/logo.svg\" class=\"boot-splash-logo\" /></body></html>",
    ).unwrap();
    std::fs::write(
        static_dir.path().join("site.webmanifest"),
        r#"{"name":"MailX","short_name":"MailX","icons":[]}"#,
    )
    .unwrap();
    for (f, b) in [
        ("icon.webp", b"l".as_slice()),
        ("dark.webp", b"d".as_slice()),
        ("touch.png", b"t".as_slice()),
        ("og.png", b"o".as_slice()),
        ("unlisted.png", b"x".as_slice()),
        ("unlisted.svg", b"<svg/>".as_slice()),
    ] {
        std::fs::write(custom_dir.path().join(f), b).unwrap();
    }

    let cfg = ServerConfig::from_lookup(|k| match k {
        "MAILX_DATA_DIR" => Some(data.path().to_string_lossy().into_owned()),
        "MAILX_STATIC_DIR" => Some(static_dir.path().to_string_lossy().into_owned()),
        "MAILX_CUSTOM_STATIC_DIR" => Some(custom_dir.path().to_string_lossy().into_owned()),
        "MAILX_BODY_ORIGIN" => Some(BODY_ORIGIN.to_owned()),
        "MAILX_BRAND_NAME" => Some("Acme Mail".to_owned()),
        "MAILX_APP_TITLE" => Some("Acme Mail & Co".to_owned()),
        "MAILX_APP_DESCRIPTION" => Some("Team mail".to_owned()),
        "MAILX_CUSTOM_ICON_URL" => Some("/custom/icon.webp".to_owned()),
        "MAILX_CUSTOM_ICON_DARK_URL" => Some("/custom/dark.webp".to_owned()),
        "MAILX_CUSTOM_APPLE_TOUCH_ICON_URL" => Some("/custom/touch.png".to_owned()),
        "MAILX_CUSTOM_OG_IMAGE_URL" => Some("/custom/og.png".to_owned()),
        _ => None,
    })
    .unwrap();
    seed_origin(&cfg, "https://mail.acme.test");
    let state = AppState::new(cfg).unwrap();
    let app = mailx_server::api::router(Arc::clone(&state));
    let body_app = mailx_server::body_server::router(Arc::clone(&state));

    let sess = body_json(
        app.clone()
            .oneshot(at_origin(
                get("/api/v1/auth/session", None),
                "https://mail.acme.test",
            ))
            .await
            .unwrap(),
    )
    .await;
    let icon_url = sess["data"]["branding"]["iconUrl"].as_str().unwrap();
    assert!(icon_url.starts_with("/custom/icon.webp?v="), "{icon_url}");

    let asset = app.clone().oneshot(get(icon_url, None)).await.unwrap();
    assert_eq!(asset.status(), StatusCode::OK);
    assert_eq!(
        asset.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
    assert_eq!(asset.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    let asset_csp = asset.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(
        asset_csp.contains("default-src 'none'") && asset_csp.contains("sandbox"),
        "{asset_csp}"
    );
    // Unconfigured files in MAILX_CUSTOM_STATIC_DIR must never be exposed.
    for unlisted in [
        "/custom/missing.png",
        "/custom/unlisted.png",
        "/custom/unlisted.svg",
    ] {
        assert_eq!(
            app.clone()
                .oneshot(get(unlisted, None))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND,
            "{unlisted}"
        );
    }
    assert_eq!(
        body_app
            .oneshot(
                Request::builder()
                    .uri(icon_url)
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );

    let index = app.clone().oneshot(get("/", None)).await.unwrap();
    assert_eq!(index.headers()[header::CACHE_CONTROL], "no-cache");
    let html = String::from_utf8(
        index
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(
        html.contains("<title>Acme Mail &amp; Co</title>")
            && html.contains(icon_url)
            && html.contains("media=\"(prefers-color-scheme: light)\"")
            && html.contains("media=\"(prefers-color-scheme: dark)\"")
            && html.contains("https://mail.acme.test/custom/og.png?v=")
    );
    assert!(
        !html.contains("/favicon.ico")
            && !html.contains("/favicon.svg")
            && !html.contains("/safari-pinned-tab.svg"),
        "{html}"
    );
    assert!(!html.contains("<script") && !html.contains("<style"));

    let manifest = body_json(
        app.clone()
            .oneshot(get("/site.webmanifest", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(manifest["short_name"], "Acme Mail");
    assert!(
        manifest["icons"][0]["src"]
            .as_str()
            .unwrap()
            .starts_with("/custom/touch.png?v=")
    );

    let setup = post_json(
        "/api/v1/auth/local/setup/prepare",
        json!({"email": "a@acme.test", "displayName": "A", "password": PASSWORD}),
    );
    let prep = body_json(
        app.oneshot(at_origin(setup, "https://mail.acme.test"))
            .await
            .unwrap(),
    )
    .await;
    assert!(
        prep["data"]["otpauthUri"]
            .as_str()
            .unwrap()
            .contains("issuer=Acme%20Mail")
    );
}

fn manifest_fetch(
    calls: Arc<AtomicUsize>,
    version: &'static str,
    notes: Option<&'static str>,
    pub_date: Option<&'static str>,
) -> Arc<mailx_server::updater::ManifestFetch> {
    let notes = notes.map(str::to_owned);
    let pub_date = pub_date.map(str::to_owned);
    Arc::new(move |endpoint| {
        let notes = notes.clone();
        let pub_date = pub_date.clone();
        calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            assert_eq!(endpoint, mailx_core::updater::GITHUB_MANIFEST_URL);
            Some(mailx_core::updater::Manifest {
                version: version.to_owned(),
                notes,
                pub_date,
            })
        })
    })
}

fn update_checks(revision: u64, enabled: bool) -> Value {
    json!({ "revision": revision, "updateCheckEnabled": enabled })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn instance_commands_require_a_session_origin_and_csrf_even_during_core_failure() {
    let (harness, owner, _) = register_with_blocked_mailbox().await;
    for path in [
        GET_SETTINGS,
        SAVE_SETTINGS,
        "/api/v1/rpc/instance_update_network",
        "/api/v1/rpc/instance_begin_access",
        "/api/v1/rpc/instance_confirm_access",
        "/api/v1/rpc/instance_cancel_access",
    ] {
        harness
            .assert_unauthorized(post_json(path, json!({})), "unauthenticated")
            .await;
        for token in [None, Some("wrong")] {
            harness
                .assert_auth_error(
                    write("POST", path, &owner, token, json!({})),
                    StatusCode::FORBIDDEN,
                    "csrf_invalid",
                )
                .await;
        }
        let mut foreign = owner.post(path, json!({}));
        foreign
            .headers_mut()
            .insert(header::ORIGIN, BODY_ORIGIN.parse().unwrap());
        harness
            .assert_auth_error(foreign, StatusCode::FORBIDDEN, "csrf_invalid")
            .await;
    }
    let snapshot = harness.auth_data(owner.post(GET_SETTINGS, json!({}))).await;
    assert_eq!(snapshot["startup"]["state"], "failed");
    assert_eq!(snapshot["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(snapshot["bodyOrigin"], BODY_ORIGIN);
    assert_eq!(snapshot["externalMasterKey"], true);
    assert_eq!(snapshot["updateCheckEnabled"], true);
    assert_eq!(snapshot["revision"], 0);
    for viewer in [None, Some(&owner)] {
        let dto = harness.auth_data(get("/api/v1/auth/session", viewer)).await;
        for field in [
            "access",
            "pendingAccess",
            "allowedPrivateHosts",
            "allowPrivateOutbound",
            "allowCustomProxies",
            "remoteMcp",
            "externalMasterKey",
            "updateCheckEnabled",
        ] {
            assert!(dto.get(field).is_none(), "unexpected session field {field}");
            assert!(
                snapshot.get(field).is_some(),
                "missing instance setting {field}"
            );
        }
    }
    harness
        .assert_auth_error(
            owner.post(GET_SETTINGS, json!({"revision": 0})),
            StatusCode::BAD_REQUEST,
            "validation",
        )
        .await;
    for payload in [
        json!({}),
        json!([0, false]),
        json!({"revision": 0, "updateCheckEnabled": "false"}),
        json!({"revision": 0, "updateCheckEnabled": false, "dataDir": "/tmp"}),
    ] {
        harness
            .assert_auth_error(
                owner.post(SAVE_SETTINGS, payload),
                StatusCode::BAD_REQUEST,
                "validation",
            )
            .await;
    }
    let saved = harness
        .auth_data(owner.post(SAVE_SETTINGS, update_checks(0, false)))
        .await;
    assert_eq!(saved["revision"], 1);
    assert_eq!(saved["updateCheckEnabled"], false);
    assert_eq!(
        harness.auth_data(owner.post(GET_SETTINGS, json!({}))).await,
        saved
    );
    assert_eq!(
        harness
            .auth_data(owner.post("/api/v1/rpc/updater_check", json!({})))
            .await["phase"],
        "idle"
    );
    harness.assert_mailbox_unavailable(&owner).await;
}

#[tokio::test]
async fn candidate_uses_its_own_proxy_policy_to_distinguish_the_body_site() {
    let target = "https://next.example.test";
    let harness = Harness::configured_with(
        &[("MAILX_BODY_ORIGIN", "http://next.example.test")],
        |config| {
            seed_origin(config, PUBLIC_ORIGIN);
            rusqlite::Connection::open(config.data_dir.join(AUTH_DB))
                .unwrap()
                .execute(
                    "UPDATE instance_settings SET config_json = json_set(config_json, '$.access.trustedProxies', json_array())",
                    [],
                )
                .unwrap();
        },
    );
    let owner = setup_owner(&harness).await;
    let pending = harness.auth_data(owner.post("/api/v1/rpc/instance_begin_access", json!({
        "revision": 0, "access": {"publicOrigin": target, "additionalOrigins": [], "trustedProxies": ["127.0.0.1"]}
    }))).await;
    assert_eq!(pending["access"]["trustedProxies"], json!([]));
    let (verified, dto) = harness
        .issued_session(at_origin(login(json!({})), target))
        .await;
    assert_eq!(dto["confirmationOnly"], true);
    let confirm = json!({"revision": 1, "id": pending["pendingAccess"]["id"]});
    let accepted = harness
        .auth_data(at_origin(
            verified.post("/api/v1/rpc/instance_confirm_access", confirm),
            target,
        ))
        .await;
    assert_eq!(accepted["access"]["publicOrigin"], target);
    let body = at_origin(
        get("/api/v1/auth/session", None),
        "http://next.example.test",
    );
    assert_eq!(harness.send(body).await.status(), StatusCode::FORBIDDEN);
    assert!(harness.state.shutdown().await);
}

#[tokio::test]
async fn access_confirmation_requires_a_fresh_login_at_the_candidate_and_survives_restart() {
    const TARGET: &str = "https://next.example.test";
    const BEGIN: &str = "/api/v1/rpc/instance_begin_access";
    const CONFIRM: &str = "/api/v1/rpc/instance_confirm_access";
    let (harness, owner) = Harness::with_bound_owner().await;
    let (external, _) = harness.oidc_browser(json!({})).await;
    let mut events = harness.open_events(&owner, None).await;
    let email = import_picture(&harness, &owner).await;
    let prepared = harness
        .auth_data(owner.post(&format!("/api/v1/emails/{email}/body/prepare"), json!({})))
        .await;
    let access =
        json!({"publicOrigin": TARGET, "additionalOrigins": [], "trustedProxies":["127.0.0.0/8"]});
    let payload = json!({"revision": 0, "access": access});
    let pending = harness.auth_data(owner.post(BEGIN, payload.clone())).await;
    assert_eq!(pending["access"]["publicOrigin"], PUBLIC_ORIGIN);
    assert_eq!(pending["pendingAccess"]["canConfirm"], false);
    let confirm = json!({"revision": 1, "id": pending["pendingAccess"]["id"]});
    harness
        .assert_auth_error(
            owner.post(BEGIN, payload),
            StatusCode::CONFLICT,
            "revision_conflict",
        )
        .await;
    harness
        .assert_auth_error(
            at_origin(owner.post(CONFIRM, confirm.clone()), TARGET),
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
        )
        .await;
    let (previous, _) = harness
        .issued_session(at_origin(login(json!({})), TARGET))
        .await;
    let (verified, dto) = harness
        .issued_session(at_origin(login(json!({})), TARGET))
        .await;
    assert_eq!(dto["confirmationOnly"], true);
    assert_oidc_unavailable(&dto);
    harness
        .assert_auth_error(
            at_origin(previous.post(CONFIRM, confirm.clone()), TARGET),
            StatusCode::BAD_REQUEST,
            "validation",
        )
        .await;
    for request in [
        get("/api/v1/accounts", Some(&verified)),
        get("/api/v1/events", Some(&verified)),
        verified.post(SAVE_SETTINGS, update_checks(1, false)),
        verified.post("/api/v1/rpc/emails_list", json!({})),
    ] {
        harness
            .assert_auth_error(
                at_origin(request, TARGET),
                StatusCode::FORBIDDEN,
                "csrf_invalid",
            )
            .await;
    }
    assert_eq!(
        harness
            .auth_data(get("/api/v1/auth/session", Some(&owner)))
            .await["oidcEnabled"],
        true
    );
    harness
        .assert_auth_error(
            owner.post(CONFIRM, confirm.clone()),
            StatusCode::BAD_REQUEST,
            "validation",
        )
        .await;
    let accepted = harness
        .auth_data(at_origin(verified.post(CONFIRM, confirm), TARGET))
        .await;
    assert_eq!(accepted["access"], access);
    assert_eq!(accepted["revision"], 2);
    assert!(accepted["pendingAccess"].is_null());
    let db = rusqlite::Connection::open(harness.data.path().join(AUTH_DB)).unwrap();
    let external_count: i64 = db
        .query_row(
            "SELECT count(*) FROM sessions WHERE login_method = 'oidc'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(external_count, 0);
    drop(db);
    assert!(
        tokio::time::timeout(Duration::from_secs(2), events.frame())
            .await
            .unwrap()
            .is_none()
    );
    let document = format!(
        "/body/{email}/{}",
        prepared["documentToken"].as_str().unwrap()
    );
    let body = mailx_server::body_server::router(Arc::clone(&harness.state));
    assert_eq!(
        body.oneshot(get(&document, None)).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    let dto = harness
        .auth_data(at_origin(
            get("/api/v1/auth/session", Some(&external)),
            TARGET,
        ))
        .await;
    assert_anonymous_session(&dto);
    assert_oidc_unavailable(&dto);
    let dto = harness
        .auth_data(at_origin(
            get("/api/v1/auth/session", Some(&verified)),
            TARGET,
        ))
        .await;
    assert_eq!(dto["confirmationOnly"], false);
    assert!(dto["authenticated"].as_bool().unwrap());
    harness
        .assert_auth_error(
            owner.post(GET_SETTINGS, json!({})),
            StatusCode::FORBIDDEN,
            "csrf_invalid",
        )
        .await;
    let (data, config) = harness.stop().await;
    let reopened = Harness::open(data, config);
    let snapshot = reopened
        .auth_data(at_origin(verified.post(GET_SETTINGS, json!({})), TARGET))
        .await;
    assert_eq!(snapshot["access"], access);
    assert!(reopened.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn access_confirmation_rechecks_the_actual_proxy_after_login() {
    const TARGET: &str = "https://mail.example.test";
    const BEGIN: &str = "/api/v1/rpc/instance_begin_access";
    const CONFIRM: &str = "/api/v1/rpc/instance_confirm_access";
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let begin = |revision, network| {
        json!({"revision":revision, "access":{
            "publicOrigin": TARGET, "additionalOrigins":[], "trustedProxies":[network]
        }})
    };
    let initial = harness
        .auth_data(owner.post(BEGIN, begin(0, "127.0.0.0/8")))
        .await;
    let (first, _) = harness
        .issued_session(at_origin(login(json!({})), TARGET))
        .await;
    let payload = json!({"revision":1,"id":initial["pendingAccess"]["id"]});
    harness
        .auth_data(at_origin(first.post(CONFIRM, payload), TARGET))
        .await;
    let pending = harness
        .auth_data(at_origin(
            first.post(BEGIN, begin(2, "127.0.0.1/32")),
            TARGET,
        ))
        .await;
    let (verified, _) = harness
        .issued_session(at_origin(login(json!({})), TARGET))
        .await;
    let removed_proxy = |path, payload| {
        let mut req = at_origin(verified.post(path, payload), TARGET);
        req.extensions_mut().insert(axum::extract::ConnectInfo(
            "127.0.0.2:9876".parse::<std::net::SocketAddr>().unwrap(),
        ));
        req
    };
    let view = harness
        .auth_data(removed_proxy(GET_SETTINGS, json!({})))
        .await;
    assert_eq!(view["pendingAccess"]["canConfirm"], false);
    let confirm = json!({"revision":3,"id":pending["pendingAccess"]["id"]});
    harness
        .assert_auth_error(
            removed_proxy(CONFIRM, confirm.clone()),
            StatusCode::BAD_REQUEST,
            "validation",
        )
        .await;
    let result = harness
        .auth_data(at_origin(verified.post(CONFIRM, confirm), TARGET))
        .await;
    assert_eq!(result["revision"], 4);
    assert!(harness.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_reject_stale_writers_and_publish_only_after_commit() {
    let harness = Harness::new();
    let first = setup_owner(&harness).await;
    let (second, _) = harness.issued_session(login(json!({}))).await;
    let (a, b) = tokio::join!(
        harness.send(first.post(SAVE_SETTINGS, update_checks(0, false))),
        harness.send(second.post(SAVE_SETTINGS, update_checks(0, false))),
    );
    let (winner, conflict) = if a.status() == StatusCode::OK {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(winner.status(), StatusCode::OK);
    assert_eq!(winner.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(&body_json(conflict).await), "revision_conflict");
    assert!(!harness.state.updater.enabled());
    let saved = body_json(winner).await["data"].take();
    assert_eq!(saved["revision"], 1);
    assert_eq!(
        harness
            .auth_data(first.post(SAVE_SETTINGS, update_checks(1, false)))
            .await,
        saved
    );
    let db = rusqlite::Connection::open(harness.data.path().join(AUTH_DB)).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_audit BEFORE INSERT ON audit_log
                      WHEN NEW.action = 'instance_settings_changed'
                      BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;",
    )
    .unwrap();
    harness
        .assert_auth_error(
            second.post(SAVE_SETTINGS, update_checks(1, true)),
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
        )
        .await;
    assert_eq!(
        harness
            .auth_data(second.post(GET_SETTINGS, json!({})))
            .await,
        saved
    );
    assert!(!harness.state.updater.enabled());
    db.execute_batch("DROP TRIGGER fail_audit").unwrap();
    drop(db);
    let (data, config) = harness.stop().await;
    let harness = Harness::open(data, config);
    assert!(!harness.state.updater.enabled());
    let loaded = harness.auth_data(first.post(GET_SETTINGS, json!({}))).await;
    assert_eq!(loaded["revision"], 1);
    assert_eq!(loaded["updateCheckEnabled"], false);
    let next = harness
        .auth_data(second.post(SAVE_SETTINGS, update_checks(1, true)))
        .await;
    assert_eq!(next["revision"], 2);
    assert!(harness.state.updater.enabled());
    assert!(harness.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updater_rpc_requires_a_session_and_reports_a_notify_only_snapshot() {
    let harness = Harness::new();

    for command in ["updater_get_state", "updater_check"] {
        let anonymous = harness
            .send(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/rpc/{command}"))
                    .header(header::HOST, "127.0.0.1:8080")
                    .header(header::ORIGIN, PUBLIC_ORIGIN)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .expect("request builds"),
            )
            .await;
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED, "{command}");
    }

    let session = setup_owner(&harness).await;

    let without_csrf = harness
        .send(write(
            "POST",
            "/api/v1/rpc/updater_get_state",
            &session,
            None,
            json!({}),
        ))
        .await;
    assert_eq!(without_csrf.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body_json(without_csrf).await), "csrf_invalid");

    let state = harness
        .send(write(
            "POST",
            "/api/v1/rpc/updater_get_state",
            &session,
            Some(&session.csrf),
            json!({}),
        ))
        .await;
    assert_eq!(state.status(), StatusCode::OK);
    let payload = body_json(state).await;
    assert_eq!(payload["ok"], true);
    assert_eq!(
        payload["data"],
        json!({ "canInstall": false, "installOnQuit": false, "phase": "idle" })
    );

    for command in [
        "updater_download",
        "updater_cancel",
        "updater_restart",
        "updater_acknowledge_installed",
    ] {
        let response = harness
            .send(write(
                "POST",
                &format!("/api/v1/rpc/{command}"),
                &session,
                Some(&session.csrf),
                json!({}),
            ))
            .await;
        assert_eq!(response.status(), StatusCode::OK, "{command}");
        let payload = body_json(response).await;
        assert_eq!(payload["ok"], false, "{command}");
        assert_eq!(error_code(&payload), "unsupported", "{command}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updater_check_announces_a_newer_release_without_installing() {
    let calls = Arc::new(AtomicUsize::new(0));
    let updater = mailx_server::updater::Updater::with_fetcher(
        true,
        "0.9.7",
        manifest_fetch(
            Arc::clone(&calls),
            "0.10.0",
            Some("- Faster sync"),
            Some("2026-01-01T00:00:00Z"),
        ),
        mailx_core::UpdateSource::Github,
    );
    let harness = Harness::with_updater(updater);
    let session = setup_owner(&harness).await;

    let response = harness
        .send(write(
            "POST",
            "/api/v1/rpc/updater_check",
            &session,
            Some(&session.csrf),
            json!({}),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let payload = body_json(response).await;
    assert_eq!(payload["ok"], true);
    assert_eq!(
        payload["data"],
        json!({
            "canInstall": false,
            "installOnQuit": false,
            "phase": "available",
            "version": "0.10.0",
            "current": "0.9.7",
            "notes": "- Faster sync",
            "date": 1767225600i64,
        })
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // The notice is global: a later read returns the same snapshot.
    let state = harness
        .send(write(
            "POST",
            "/api/v1/rpc/updater_get_state",
            &session,
            Some(&session.csrf),
            json!({}),
        ))
        .await;
    assert_eq!(body_json(state).await["data"], payload["data"]);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updater_check_stays_idle_when_update_checks_are_disabled() {
    let calls = Arc::new(AtomicUsize::new(0));
    let updater = mailx_server::updater::Updater::with_fetcher(
        true,
        "0.9.7",
        manifest_fetch(Arc::clone(&calls), "0.10.0", None, None),
        mailx_core::UpdateSource::Github,
    );
    let harness = Harness::with_updater(updater);
    let session = setup_owner(&harness).await;
    harness
        .auth_data(session.post(SAVE_SETTINGS, update_checks(0, false)))
        .await;

    let response = harness
        .send(write(
            "POST",
            "/api/v1/rpc/updater_check",
            &session,
            Some(&session.csrf),
            json!({}),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let payload = body_json(response).await;
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["data"]["phase"], "idle");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    harness
        .auth_data(session.post(SAVE_SETTINGS, update_checks(1, true)))
        .await;
    let checked = harness
        .auth_data(session.post("/api/v1/rpc/updater_check", json!({})))
        .await;
    assert_eq!(checked["phase"], "available");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn emails_download_attachment_streams_bytes_without_blocking_runtime_panic() {
    const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
    const PNG_HEADER: &[u8] = b"\x89PNG\r\n\x1a\n";

    let harness = Harness::new();
    let session = setup_owner(&harness).await;
    let runtime = harness.runtime();
    let eml_dir = tempfile::tempdir().expect("temp eml dir");
    let eml_path = eml_dir.path().join("sample.eml");
    std::fs::write(
        &eml_path,
        format!(
            "From: sender@example.test\r\n\
             To: admin@example.test\r\n\
             Subject: Streaming attachment\r\n\
             Message-ID: <stream-att@example.test>\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=mix\r\n\r\n\
             --mix\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\r\n\
             hello\r\n\
             --mix\r\n\
             Content-Type: image/png\r\n\
             Content-Disposition: attachment; filename=\"pixel.png\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n\
             {PNG_B64}\r\n\
             --mix--\r\n"
        ),
    )
    .expect("write eml");

    let (email_id, attachment_id) = runtime
        .run_blocking(move |core| {
            let folder = core.create_local_folder("Attachments", None)?;
            core.import_local_messages(&folder.id, &[eml_path])?;
            let page = core.list_emails(&mailx_core::mail::EmailListQuery {
                folder_id: Some(folder.id),
                ..mailx_core::mail::EmailListQuery::default()
            })?;
            let email_id = page.items[0].id.clone();
            let detail = core.get_email(&email_id)?;
            let attachment_id = detail.attachments[0].id.clone();
            Ok((email_id, attachment_id))
        })
        .await
        .expect("setup succeeds");

    let response = harness
        .send(get(
            &format!("/api/v1/emails/{email_id}/attachments/{attachment_id}/download"),
            Some(&session),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    let disposition = response
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        disposition.contains("pixel.png"),
        "expected filename in Content-Disposition, got {disposition}"
    );
    let body = response
        .into_body()
        .collect()
        .await
        .expect("streamed body collects")
        .to_bytes();
    assert!(body.starts_with(PNG_HEADER));
    assert_eq!(body.len(), 69);
}

fn server_command(work_dir: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_mailx-server"));
    command.env_clear().current_dir(work_dir);
    for name in ["TMP", "TEMP", "TMPDIR"] {
        command.env(name, work_dir);
    }
    command
}

async fn run_cli_init_owner(
    args: Vec<String>,
    envs: Vec<(String, String)>,
) -> std::process::Output {
    tokio::task::spawn_blocking(move || {
        let work = instance_dir();
        server_command(work.path())
            .arg("init-owner")
            .args(args)
            .envs(envs)
            .output()
            .expect("run init-owner")
    })
    .await
    .unwrap()
}

#[test]
fn owner_cli_rejects_usage_errors_before_loading_configuration() {
    let work = instance_dir();
    for args in [
        &["serve", "--data-dir", "unexpected"][..],
        &["serve", "extra"],
        &["init-owner"],
        &["init-owner", "--email"],
        &["init-owner", "--email", "--data-dir", "unexpected"],
        &["init-owner", "--email", "a@b", "--email", "a@b"],
        &["init-owner", "--email", "a@b", "--password", "unsupported"],
    ] {
        let out = server_command(work.path())
            .args(args)
            .env("MAILX_DATA_DIR_FILE", "missing")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty());
        if args[0] == "serve" {
            assert!(String::from_utf8_lossy(&out.stderr).contains("MAILX_DATA_DIR_FILE"));
        }
    }
    assert!(instance_snapshot(work.path()).is_empty());
}

#[test]
fn maintenance_commands_respect_explicit_paths_and_file_precedence() {
    let work = instance_dir();
    let root = work.path().join("chosen volume");
    let location = work.path().join("location");
    let from_file = || {
        let mut command = server_command(work.path());
        command
            .env("MAILX_DATA_DIR", "ignored")
            .env("MAILX_DATA_DIR_FILE", &location);
        command
    };
    let init = ["init-owner", "--email", "owner@example.test"];
    // An explicit CLI value takes precedence even when the file cannot be read.
    let out = from_file()
        .args(init)
        .arg("--data-dir")
        .arg(&root)
        .output()
        .unwrap();
    assert!(out.status.success());
    std::fs::write(&location, "  chosen volume  \r\nignored").unwrap();
    assert_eq!(
        from_file().args(init).output().unwrap().status.code(),
        Some(3)
    );
    for command in [
        ["reset-owner", "--email", "owner@example.test"],
        ["recover-access", "--origin", PUBLIC_ORIGIN],
    ] {
        assert_eq!(
            server_command(work.path())
                .args(command)
                .output()
                .unwrap()
                .status
                .code(),
            Some(1)
        );
        assert!(from_file().args(command).output().unwrap().status.success());
    }
    assert!(!work.path().join("ignored").exists());
    assert!(!work.path().join("data").exists());
}

#[cfg(unix)]
#[test]
fn a_padded_directory_file_name_cannot_redirect_the_server_or_maintenance() {
    let work = instance_dir();
    let init = ["init-owner", "--email", "owner@example.test"];
    let cli = || {
        let mut command = server_command(work.path());
        command.env("MAILX_DATA_DIR_FILE", "location ");
        command
    };
    std::fs::write(work.path().join("location "), "original").unwrap();
    std::fs::write(work.path().join("location"), "neighbour").unwrap();
    for name in ["original", "neighbour"] {
        // Explicit CLI paths still bypass the ambiguous file source.
        let out = cli()
            .args(init)
            .args(["--data-dir", name])
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    let before = instance_snapshot(work.path());
    // Bound the serve test even if a regression lets it reach the listener.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    for args in [
        &["serve"][..],
        &init,
        &["reset-owner", "--email", "owner@example.test"],
        &["recover-access", "--origin", PUBLIC_ORIGIN],
    ] {
        let out = cli()
            .args(args)
            .env("MAILX_BIND", port.local_addr().unwrap().to_string())
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
        assert!(
            err.contains("MAILX_DATA_DIR_FILE") && err.contains("whitespace"),
            "{args:?}: {err}"
        );
        assert!(out.stdout.is_empty());
        assert_eq!(instance_snapshot(work.path()), before);
    }
    // Padding is harmless only when the literal file name does not exist.
    std::fs::remove_file(work.path().join("location ")).unwrap();
    assert_eq!(cli().args(init).output().unwrap().status.code(), Some(3));
}

#[cfg(unix)]
#[test]
fn a_padded_path_cannot_redirect_maintenance_to_a_neighbouring_instance() {
    let work = instance_dir();
    let init = ["init-owner", "--email", "owner@example.test"];
    for name in ["volume", "other"] {
        assert!(
            server_command(work.path())
                .args(init)
                .args(["--data-dir", name])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    std::fs::rename(work.path().join("other"), work.path().join("volume ")).unwrap();
    std::fs::write(work.path().join("location"), "volume \r\n").unwrap();
    let before = instance_snapshot(work.path());
    for command in [
        init,
        ["reset-owner", "--email", "owner@example.test"],
        ["recover-access", "--origin", PUBLIC_ORIGIN],
    ] {
        for source in ["--data-dir", "MAILX_DATA_DIR", "MAILX_DATA_DIR_FILE"] {
            let mut cli = server_command(work.path());
            cli.args(command);
            match source {
                "--data-dir" => cli.args([source, "volume "]),
                "MAILX_DATA_DIR" => cli.env(source, "volume "),
                _ => cli.env(source, "location"),
            };
            let out = cli.output().unwrap();
            assert_eq!(out.status.code(), Some(1), "{command:?} {source}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("whitespace"));
            assert_eq!(instance_snapshot(work.path()), before);
        }
    }
}

#[test]
fn cli_init_owner_distinguishes_a_missing_mail_database_from_an_invalid_path() {
    let work = instance_dir();
    let root = work.path().join("data");
    let init = || {
        server_command(work.path())
            .args(["init-owner", "--email", "owner@example.test"])
            .output()
            .unwrap()
    };
    assert!(init().status.success());
    let id: String = rusqlite::Connection::open(root.join(AUTH_DB))
        .unwrap()
        .query_row("SELECT instance_id FROM instance", [], |row| row.get(0))
        .unwrap();
    let database = mail_database(&root, id.parse().unwrap());
    let check = |expected| {
        let before = instance_snapshot(&root);
        let out = init();
        assert_eq!(
            out.status.code(),
            Some(expected),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stdout.is_empty());
        assert_eq!(instance_snapshot(&root), before);
    };
    check(3);
    std::fs::create_dir(&database).unwrap();
    check(1);
    std::fs::remove_dir(&database).unwrap();
    std::fs::write(&database, []).unwrap();
    check(1);
    std::fs::remove_file(&database).unwrap();
    check(3);
}

fn provision_stopped_instance(root: &Path) -> std::process::Output {
    let work = instance_dir();
    server_command(work.path())
        .env("MAILX_MASTER_KEY", "ab".repeat(32))
        .args(["init-owner", "--email", "owner@example.test", "--data-dir"])
        .arg(root)
        .output()
        .unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn cli_init_owner_checks_write_access_before_registration_and_before_skipping() {
    // Root can still write through mode 0500. The image test runs as the service user.
    if rustix::process::geteuid().is_root() {
        return;
    }
    let (data, _) = Harness::new().stop().await;
    let root = data.path();
    for expected in [0, 3] {
        let before = instance_snapshot(root);
        for name in ["mail", "auth", AUTH_DB] {
            let path = root.join(name);
            let original = std::fs::metadata(&path).unwrap().permissions();
            let mut readonly = original.clone();
            readonly.set_readonly(true);
            std::fs::set_permissions(&path, readonly).unwrap();
            let out = provision_stopped_instance(root);
            std::fs::set_permissions(&path, original).unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(1), "{name}: {err}");
            assert!(err.contains(name), "{name}: {err}");
            assert!(out.stdout.is_empty());
            assert_eq!(instance_snapshot(root), before);
        }
        assert_eq!(
            provision_stopped_instance(root).status.code(),
            Some(expected)
        );
    }
}

#[tokio::test]
async fn cli_init_owner_checks_sqlite_sidecars_without_modifying_the_mailbox() {
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (data, _) = harness.stop().await;
    let root = data.path();
    let database = mail_database(root, owner.instance_id);
    let check = |expected, suffix: &str| {
        let before = instance_snapshot(root);
        let out = provision_stopped_instance(root);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(expected), "{suffix}: {err}");
        assert!(expected == 3 || err.contains(suffix), "{suffix}: {err}");
        assert!(out.stdout.is_empty());
        assert_eq!(instance_snapshot(root), before);
    };
    for suffix in ["-journal", "-shm", "-wal"] {
        let path = database.with_extension(format!("sqlite3{suffix}"));
        std::fs::create_dir(&path).unwrap();
        check(1, suffix);
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, []).unwrap();
        check(3, suffix);
        std::fs::remove_file(path).unwrap();
    }
    check(3, "");
}

#[test]
fn cli_only_initializes_one_owner_and_validates_before_skipping() {
    let work = instance_dir();
    let root = work.path().join("data");
    let init = || {
        let mut command = server_command(work.path());
        command.args([
            "init-owner",
            "--email",
            "Owner@Example.Test",
            "--public-origin",
            PUBLIC_ORIGIN,
        ]);
        command
    };
    let start = || {
        init()
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let children = [start(), start()];
    let mut created = 0;
    for child in children {
        let output = child.wait_with_output().unwrap();
        if output.status.success() {
            created += 1;
            assert_eq!(
                String::from_utf8_lossy(&output.stdout)
                    .matches("Initial Password")
                    .count(),
                1
            );
        } else {
            assert!(matches!(output.status.code(), Some(1 | 3)));
            assert!(output.stdout.is_empty());
        }
    }
    assert_eq!(created, 1);
    let snapshot = instance_snapshot(&root);
    let assert_code = |out: std::process::Output, code| {
        assert_eq!(out.status.code(), Some(code));
        assert!(out.stdout.is_empty());
        assert_eq!(instance_snapshot(&root), snapshot);
    };
    assert_code(init().output().unwrap(), 3);
    assert_code(
        init()
            .args(["--trusted-proxy", "invalid"])
            .output()
            .unwrap(),
        1,
    );
    assert_code(
        init()
            .args(["--password-file", "missing"])
            .output()
            .unwrap(),
        1,
    );
    assert_code(
        init()
            .env("MAILX_MASTER_KEY", "ab".repeat(32))
            .output()
            .unwrap(),
        1,
    );
    // An existing workbench origin may conflict even if the CLI omits --public-origin.
    assert_code(
        server_command(work.path())
            .args(["init-owner", "--email", "owner@example.test"])
            .env("MAILX_BIND", "127.0.0.1:9876")
            .env("MAILX_BODY_ORIGIN", PUBLIC_ORIGIN)
            .output()
            .unwrap(),
        1,
    );
    let db = rusqlite::Connection::open(root.join(AUTH_DB)).unwrap();
    let result: (String, i32, i32) = db
        .query_row(
            "SELECT setup_state, (SELECT count(*) FROM audit_log WHERE action = 'cli_init_owner'),
         (SELECT count(*) FROM sessions) FROM instance",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(result, ("registered".into(), 1, 0));
    db.execute("UPDATE instance SET setup_state = 'empty'", [])
        .unwrap();
    assert_eq!(init().output().unwrap().status.code(), Some(1));
    db.execute("UPDATE instance SET setup_state = 'registered'", [])
        .unwrap();
    db.execute("UPDATE owner SET password_hash = 'damaged'", [])
        .unwrap();
    assert_eq!(init().output().unwrap().status.code(), Some(1));
}

#[tokio::test]
async fn cli_owner_registration_rolls_back_failed_audit_and_retries_on_the_same_volume() {
    let harness = Harness::new();
    let args = vec![
        "--email".into(),
        "owner@example.test".into(),
        "--public-origin".into(),
        PUBLIC_ORIGIN.into(),
        "--trusted-proxy".into(),
        "10.0.0.0/8".into(),
    ];
    let env = vec![
        (
            "MAILX_DATA_DIR".into(),
            harness.data.path().to_string_lossy().into_owned(),
        ),
        ("MAILX_MASTER_KEY".into(), "ab".repeat(32)),
    ];
    let locked = run_cli_init_owner(args.clone(), env.clone()).await;
    assert_eq!(locked.status.code(), Some(1));
    assert!(locked.stdout.is_empty());
    let (data, _) = harness.stop().await;
    let db = rusqlite::Connection::open(data.path().join(AUTH_DB)).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_init BEFORE INSERT ON audit_log
        WHEN NEW.action = 'cli_init_owner' BEGIN SELECT RAISE(ABORT, 'test rollback'); END;",
    )
    .unwrap();
    let before = instance_snapshot(data.path());
    let failed = run_cli_init_owner(args.clone(), env.clone()).await;
    assert_eq!(failed.status.code(), Some(1));
    assert!(failed.stdout.is_empty());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("test rollback"));
    assert_eq!(instance_snapshot(data.path()), before);
    db.execute_batch("DROP TRIGGER reject_init").unwrap();
    let retried = run_cli_init_owner(args, env).await;
    assert!(retried.status.success());
    let state: (String, i32, String) = db
        .query_row(
            "SELECT setup_state, revision, json_extract(config_json, '$.access.publicOrigin')
         FROM instance JOIN instance_settings USING (id)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(state, ("registered".into(), 1, PUBLIC_ORIGIN.into()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_init_owner_rejects_invalid_inputs_before_creating_a_volume() {
    let https_origin = format!("{}://mail.example.test", "https");
    let port_zero_origin = format!("{}://mail.example.test:0", "https");
    let master_key = "ab".repeat(32);
    let scratch = tempfile::tempdir().unwrap();
    let fresh_root = scratch.path().join("fresh-vol");
    let short_pw = scratch.path().join("short.pw");
    std::fs::write(&short_pw, "   1234567   \n").unwrap();

    let removed_oidc = run_cli_init_owner(
        vec![
            "--data-dir".into(),
            fresh_root.to_string_lossy().into_owned(),
            "--email".into(),
            "owner@example.test".into(),
            "--oidc-issuer".into(),
            https_origin.clone(),
        ],
        vec![("MAILX_MASTER_KEY".into(), master_key.clone())],
    )
    .await;
    assert_eq!(removed_oidc.status.code(), Some(2));
    assert!(!fresh_root.exists());

    for bad_args in [
        vec![
            "--data-dir".into(),
            fresh_root.to_string_lossy().into_owned(),
            "--email".into(),
            "owner@exam_ple.test".into(),
        ],
        vec![
            "--data-dir".into(),
            fresh_root.to_string_lossy().into_owned(),
            "--email".into(),
            "owner@example.test".into(),
            "--public-origin".into(),
            port_zero_origin,
        ],
        vec![
            "--data-dir".into(),
            fresh_root.to_string_lossy().into_owned(),
            "--email".into(),
            "owner@example.test".into(),
            "--password-file".into(),
            short_pw.to_string_lossy().into_owned(),
        ],
    ] {
        let out = run_cli_init_owner(
            bad_args,
            vec![("MAILX_MASTER_KEY".into(), master_key.clone())],
        )
        .await;
        assert_eq!(out.status.code(), Some(1));
        assert!(!fresh_root.exists());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_init_owner_provisions_access_and_preserves_existing_sessions_on_reruns() {
    let scratch = tempfile::tempdir().unwrap();
    let https_origin = format!("{}://mail.example.test", "https");
    let master_key = "ab".repeat(32);
    let (data, config) = Harness::new().stop().await;
    let empty_snapshot = instance_snapshot(data.path());
    let failed_proxy = run_cli_init_owner(
        vec![
            "--data-dir".into(),
            data.path().to_string_lossy().into_owned(),
            "--email".into(),
            "owner@example.test".into(),
            "--trusted-proxy".into(),
            "invalid-cidr".into(),
        ],
        vec![
            ("MAILX_MASTER_KEY".into(), master_key.clone()),
            ("MAILX_BODY_ORIGIN".into(), BODY_ORIGIN.into()),
        ],
    )
    .await;
    assert_eq!(failed_proxy.status.code(), Some(1));
    assert_eq!(instance_snapshot(data.path()), empty_snapshot);

    let pw_file = scratch.path().join("owner.pw");
    std::fs::write(
        &pw_file,
        " \u{feff}correct horse battery\u{85}  \nsecond-line-ignored\n",
    )
    .unwrap();
    let padded_data_dir = format!("  {}  ", data.path().display());
    let ok_out = run_cli_init_owner(
        vec![
            "--data-dir".into(),
            padded_data_dir,
            "--email".into(),
            "  Owner@Example.Test  ".into(),
            "--display-name".into(),
            "  Headless Owner  ".into(),
            "--password-file".into(),
            pw_file.to_string_lossy().into_owned(),
            "--public-origin".into(),
            format!("{https_origin}:443/"),
            "--trusted-proxy".into(),
            "127.0.0.1/32".into(),
            "--trusted-proxy".into(),
            "127.0.0.1".into(),
            "--trusted-proxy".into(),
            "192.0.2.0/24".into(),
        ],
        vec![
            ("MAILX_MASTER_KEY".into(), master_key.clone()),
            ("MAILX_BODY_ORIGIN".into(), BODY_ORIGIN.into()),
        ],
    )
    .await;
    assert!(
        ok_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let stdout = String::from_utf8_lossy(&ok_out.stdout);
    assert!(stdout.contains("Owner initialized for owner@example.test."));
    assert!(stdout.contains("Two-factor authentication is disabled by default"));
    assert!(!stdout.contains("Initial Password"));

    let harness = Harness::open(data, config);
    wait_for_ready(&harness.app).await;
    let anon = harness
        .auth_data(at_origin(get("/api/v1/auth/session", None), &https_origin))
        .await;
    assert_anonymous_session(&anon);
    assert_eq!(anon["setupRequired"], false);
    assert_eq!(anon["oidcEnabled"], false);
    harness
        .assert_auth_error(
            at_origin(local_setup_request(SETUP), &https_origin),
            StatusCode::CONFLICT,
            "setup_unavailable",
        )
        .await;

    // Login succeeds both with trimmed passphrase and outer-whitespace-padded input.
    let (session, login_dto) = harness
        .issued_session(at_origin(
            post_json(
                LOGIN,
                json!({
                    "email": "owner@example.test",
                    "password": "  correct horse battery\n",
                }),
            ),
            &https_origin,
        ))
        .await;
    assert_eq!(login_dto["owner"]["email"], "owner@example.test");
    assert_eq!(login_dto["owner"]["displayName"], "Headless Owner");
    assert_eq!(login_dto["owner"]["totpEnabled"], false);
    let settings = harness
        .auth_data(at_origin(
            session.post(GET_SETTINGS, json!({})),
            &https_origin,
        ))
        .await;
    assert_eq!(settings["access"]["publicOrigin"], https_origin);
    assert_eq!(
        settings["access"]["trustedProxies"],
        json!(["127.0.0.1", "192.0.2.0/24"])
    );

    // Restart server and verify both existing session and fresh local login remain valid.
    let (data, config) = harness.stop().await;
    let reopened = Harness::open(data, config);
    wait_for_ready(&reopened.app).await;
    let resumed = reopened
        .auth_data(at_origin(
            get("/api/v1/auth/session", Some(&session)),
            &https_origin,
        ))
        .await;
    assert_eq!(resumed["authenticated"], true);
    assert_eq!(resumed["owner"]["email"], "owner@example.test");
    let (_, fresh_login) = reopened
        .issued_session(at_origin(
            post_json(
                LOGIN,
                json!({
                    "email": "owner@example.test",
                    "password": "correct horse battery",
                }),
            ),
            &https_origin,
        ))
        .await;
    assert_eq!(fresh_login["authenticated"], true);

    // Stop and verify re-running init-owner on the registered volume fails closed without mutating disk.
    let (data, config) = reopened.stop().await;
    let registered_snapshot = instance_snapshot(data.path());
    std::fs::write(&pw_file, "different initial passphrase").unwrap();
    let same_owner = run_cli_init_owner(
        vec![
            "--email".into(),
            "  OWNER@example.test  ".into(),
            "--password-file".into(),
            pw_file.to_string_lossy().into_owned(),
            "--public-origin".into(),
            PUBLIC_ORIGIN.into(),
            "--trusted-proxy".into(),
            "192.0.2.0/24".into(),
        ],
        vec![
            (
                "MAILX_DATA_DIR".into(),
                data.path().to_string_lossy().into_owned(),
            ),
            ("MAILX_MASTER_KEY".into(), master_key.clone()),
        ],
    )
    .await;
    assert_eq!(same_owner.status.code(), Some(3));
    assert!(same_owner.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&same_owner.stderr).contains("different initial passphrase"));
    assert_eq!(instance_snapshot(data.path()), registered_snapshot);
    let duplicate = run_cli_init_owner(
        vec![
            "--data-dir".into(),
            data.path().to_string_lossy().into_owned(),
            "--email".into(),
            "attacker@example.test".into(),
        ],
        vec![
            ("MAILX_MASTER_KEY".into(), master_key.clone()),
            ("MAILX_BODY_ORIGIN".into(), BODY_ORIGIN.into()),
        ],
    )
    .await;
    assert_eq!(duplicate.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&duplicate.stderr).contains("Owner is already registered"),
        "stderr: {}",
        String::from_utf8_lossy(&duplicate.stderr)
    );
    assert_eq!(instance_snapshot(data.path()), registered_snapshot);
    let after_dup = Harness::open(data, config);
    wait_for_ready(&after_dup.app).await;
    let still_valid = after_dup
        .auth_data(at_origin(
            get("/api/v1/auth/session", Some(&session)),
            &https_origin,
        ))
        .await;
    assert_eq!(still_valid["authenticated"], true);
    assert!(after_dup.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_generated_password_allows_login_and_keeps_the_session_after_restart() {
    let master_key = "ab".repeat(32);
    let gen_data = instance_dir();
    let gen_dir_str = gen_data.path().to_string_lossy().into_owned();
    let gen_out = run_cli_init_owner(
        vec!["--email".into(), "generated@example.test".into()],
        vec![
            ("MAILX_DATA_DIR".into(), format!("  {gen_dir_str}  ")),
            ("MAILX_MASTER_KEY".into(), master_key.clone()),
            ("MAILX_BODY_ORIGIN".into(), BODY_ORIGIN.into()),
        ],
    )
    .await;
    assert!(gen_out.status.success());
    let gen_stdout = String::from_utf8_lossy(&gen_out.stdout);
    let initial_pw = gen_stdout
        .lines()
        .find_map(|line| line.strip_prefix("Initial Password (printed once): "))
        .expect("printed initial password")
        .to_owned();
    assert!(initial_pw.len() >= 16);

    let gen_cfg = ServerConfig::from_lookup(|key| match key {
        "MAILX_DATA_DIR" => Some(gen_dir_str.clone()),
        "MAILX_MASTER_KEY" => Some(master_key.clone()),
        "MAILX_BODY_ORIGIN" => Some(BODY_ORIGIN.to_owned()),
        _ => None,
    })
    .unwrap();
    let gen_harness = Harness::open(gen_data, gen_cfg);
    wait_for_ready(&gen_harness.app).await;
    let (gen_session, _) = gen_harness
        .issued_session(post_json(
            LOGIN,
            json!({
                "email": "generated@example.test",
                "password": initial_pw,
            }),
        ))
        .await;
    let settings = gen_harness
        .auth_data(gen_session.post(GET_SETTINGS, json!({})))
        .await;
    assert_eq!(
        settings["access"]["trustedProxies"],
        json!(["127.0.0.0/8", "::1"])
    );
    assert_eq!(settings["revision"], 0);
    let (gen_data, gen_cfg) = gen_harness.stop().await;
    let gen_reopened = Harness::open(gen_data, gen_cfg);
    wait_for_ready(&gen_reopened.app).await;
    let gen_resumed = gen_reopened
        .auth_data(get("/api/v1/auth/session", Some(&gen_session)))
        .await;
    assert_eq!(gen_resumed["authenticated"], true);
    assert!(gen_reopened.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_password_and_email_validation_unifies_trimming_across_web_setup_login_and_change() {
    let harness = Harness::new();
    for bad_setup in [
        json!({
            "email": "owner@exam_ple.test",
            "displayName": "Owner",
            "password": PASSWORD,
        }),
        json!({
            "email": "owner@example.test",
            "displayName": "Owner",
            "password": "   1234567   ",
        }),
    ] {
        harness
            .assert_auth_error(
                post_json(SETUP, bad_setup),
                StatusCode::BAD_REQUEST,
                "validation",
            )
            .await;
    }

    let (owner, _) = harness
        .issued_session(post_json(
            SETUP,
            json!({
                "email": "owner@example.test",
                "displayName": "Owner",
                "password": " \u{feff}phrase with spaces\u{85}  ",
            }),
        ))
        .await;
    wait_for_ready(&harness.app).await;

    harness
        .assert_unauthorized(
            login(json!({ "password": "phrase  with  spaces" })),
            "invalid_credentials",
        )
        .await;
    let (_, clean_login) = harness
        .issued_session(login(json!({ "password": "phrase with spaces" })))
        .await;
    assert_eq!(clean_login["authenticated"], true);

    let (rotated, _) = harness
        .issued_session(owner.post(
            CHANGE_PASSWORD,
            password_change(
                "\u{85}phrase with spaces\u{feff}",
                " \u{feff}next internal secret\u{85} ",
            ),
        ))
        .await;
    let (_, after_change) = harness
        .issued_session(login(json!({ "password": "next internal secret" })))
        .await;
    assert_eq!(after_change["authenticated"], true);
    assert_eq!(session_instance_id(&after_change), rotated.instance_id);
    assert!(harness.state.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manage_three_browser_sessions_independently() {
    const LIST: &str = "/api/v1/auth/sessions";
    let h = Harness::configured(&[]);
    let a = setup_owner(&h).await;
    let mut req = login(json!({}));
    req.headers_mut().insert(
        header::USER_AGENT,
        "Windows Chrome/130 Edg/128".parse().unwrap(),
    );
    req.extensions_mut().insert(axum::extract::ConnectInfo(
        "127.0.0.1:8080".parse::<std::net::SocketAddr>().unwrap(),
    ));
    req.headers_mut()
        .insert("x-forwarded-for", "2001:db8::a".parse().unwrap());
    let (b, _) = h.issued_session(req).await;
    let (c, _) = h.issued_session(login(json!({}))).await;
    h.assert_unauthorized(get(LIST, None), "unauthenticated")
        .await;
    let before = chrono::Utc::now().timestamp();
    let items = h.auth_data(get(LIST, Some(&a))).await;
    assert!(
        (before..=chrono::Utc::now().timestamp()).contains(&items["serverTime"].as_i64().unwrap())
    );
    let rows = items["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["current"], true);
    assert!(!items.to_string().contains(&b.csrf));
    assert!(
        !items
            .to_string()
            .contains(&mailx_server::auth::sha256_hex(&b.cookie))
    );
    let target = rows.iter().find(|r| r["browser"] == "Edge").unwrap();
    assert_eq!(target["loginIp"], "2001:db8::a");
    let path = format!("{LIST}/{}", target["id"].as_str().unwrap());
    h.assert_auth_error(
        write("PATCH", &path, &a, Some(&b.csrf), json!({"label":"desk"})),
        StatusCode::FORBIDDEN,
        "csrf_invalid",
    )
    .await;
    h.assert_auth_error(
        write(
            "PATCH",
            &path,
            &a,
            Some(&a.csrf),
            json!({"label":"x".repeat(33)}),
        ),
        StatusCode::BAD_REQUEST,
        "validation",
    )
    .await;
    h.auth_data(write(
        "PATCH",
        &path,
        &a,
        Some(&a.csrf),
        json!({"label":" desk "}),
    ))
    .await;
    assert_eq!(
        h.auth_data(get(LIST, Some(&b))).await["sessions"][0]["label"],
        "desk"
    );
    let revoke = format!("{path}/revoke");
    let valid = json!({"password":PASSWORD});
    h.assert_auth_error(
        b.post(&revoke, valid.clone()),
        StatusCode::CONFLICT,
        "session_unavailable",
    )
    .await;
    h.assert_unauthorized(
        a.post(&revoke, json!({"password":"incorrect"})),
        "invalid_credentials",
    )
    .await;
    let id = import_picture(&h, &b).await;
    let doc = h
        .auth_data(b.post(&format!("/api/v1/emails/{id}/body/prepare"), json!({})))
        .await;
    let url = format!("/body/{id}/{}", doc["documentToken"].as_str().unwrap());
    assert_eq!(h.send(get(&url, None)).await.status(), StatusCode::OK);
    let mut events = h.open_events(&b, None).await;
    assert_eq!(
        h.auth_data(a.post(&revoke, valid.clone())).await["revokedCount"],
        1
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(2), events.frame())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        h.send(get(&url, None)).await.status(),
        StatusCode::NOT_FOUND
    );
    h.assert_signed_out(Some(&b)).await;
    h.assert_auth_error(
        a.post(&revoke, valid.clone()),
        StatusCode::CONFLICT,
        "session_unavailable",
    )
    .await;
    assert_eq!(
        h.auth_data(get(LIST, Some(&c))).await["sessions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        h.auth_data(a.post(REVOKE_OTHERS, valid)).await["revokedCount"],
        1
    );
    h.assert_signed_out(Some(&c)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_history_keeps_authentication_and_reverification_separate() {
    const HISTORY: &str = "/api/v1/auth/login-history";
    let h = Harness::new();
    let owner = setup_owner(&h).await;
    h.assert_unauthorized(get(HISTORY, None), "unauthenticated")
        .await;
    h.assert_unauthorized(
        owner.post(REVOKE_OTHERS, json!({"password":"bad"})),
        "invalid_credentials",
    )
    .await;
    for _ in 0..5 {
        h.assert_unauthorized(login(json!({"password":"bad"})), "invalid_credentials")
            .await;
    }
    h.assert_auth_error(
        login(json!({"password":"bad"})),
        StatusCode::TOO_MANY_REQUESTS,
        "rate_limited",
    )
    .await;
    let history = h.auth_data(get(HISTORY, Some(&owner))).await;
    assert_eq!(history["failedLastWeek"], 5);
    assert!(!history.to_string().contains(&owner.csrf));
    let limited = h
        .auth_data(get(&format!("{HISTORY}?kind=limited&days=1"), Some(&owner)))
        .await;
    assert_eq!(limited["events"].as_array().unwrap().len(), 1);
    h.assert_auth_error(
        get(&format!("{HISTORY}?cursor=bad"), Some(&owner)),
        StatusCode::BAD_REQUEST,
        "validation",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_alerts_are_scoped_to_the_browser_and_preserve_concurrent_logins() {
    const CLAIM: &str = "/api/v1/auth/login-alerts/claim";
    const ACK: &str = "/api/v1/auth/login-alerts/ack";
    let h = Harness::new();
    let a = setup_owner(&h).await;
    let (b, _) = h.issued_session(login(json!({}))).await;
    assert!(h.auth_data(b.post(CLAIM, json!({}))).await["alert"].is_null());
    for input in [json!({"extra": true}), json!([]), json!(null)] {
        let invalid = h.send(a.post(CLAIM, input)).await;
        assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    for (path, input) in [(CLAIM, json!({})), (ACK, json!({"claimId":"stale"}))] {
        h.assert_auth_error(
            write("POST", path, &a, Some(&b.csrf), input),
            StatusCode::FORBIDDEN,
            "csrf_invalid",
        )
        .await;
    }
    let (first, second) = tokio::join!(
        h.auth_data(a.post(CLAIM, json!({}))),
        h.auth_data(a.post(CLAIM, json!({})))
    );
    let (winner, other) = if first["alert"].is_null() {
        (second, first)
    } else {
        (first, second)
    };
    assert!(other["alert"].is_null());
    assert!(other["retryAfter"].as_i64().unwrap() > 0);
    let id = &winner["alert"]["claimId"];
    assert!(id.is_string());
    assert_eq!(winner["alert"]["count"], 1);
    let _ = h.issued_session(login(json!({}))).await;
    let _ = h.issued_session(login(json!({}))).await;
    for (actor, expected) in [(&b, false), (&a, true), (&a, false)] {
        assert_eq!(
            h.auth_data(actor.post(ACK, json!({"claimId":id}))).await["acknowledged"],
            expected
        );
    }
    let next = h.auth_data(a.post(CLAIM, json!({}))).await;
    assert_eq!(next["alert"]["count"], 2);
    assert_ne!(winner["alert"]["id"], next["alert"]["id"]);
}
