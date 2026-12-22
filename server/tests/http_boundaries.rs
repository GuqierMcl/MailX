//! HTTP boundary tests: real routers, real `AppState`, temporary data directories.
//!
//! These cover what module-internal tests cannot — that the router actually
//! refuses anonymous requests, that writes require a session-bound CSRF token
//! and a matching Origin, that one tenant's settings never leak into another's,
//! and that the body origin and Remote MCP mount are only reachable when they
//! are supposed to be.
//!
//! Deliberately not covered here yet: a body document token issued for tenant A
//! being refused by tenant B. Preparing a document needs a cached message, so
//! that one stays in `BodyTokenStore`'s unit tests until the fixture grows.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::response::Response;
use http::Request;
use http::StatusCode;
use http::header;
use http_body_util::BodyExt;
use mailx_server::config::ServerConfig;
use mailx_server::state::AppState;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

const PUBLIC_ORIGIN: &str = "http://127.0.0.1:8080";
const BODY_ORIGIN: &str = "http://127.0.0.1:8081";

struct Harness {
    state: Arc<AppState>,
    app: Router,
    /// Kept alive so the tenant and auth databases outlive the test body.
    _data: TempDir,
}

impl Harness {
    fn new() -> Self {
        let data = tempfile::tempdir().expect("temp data dir");
        let data_dir = data.path().to_string_lossy().into_owned();
        let config = ServerConfig::from_lookup(|key| {
            let value = match key {
                "MAILX_DATA_DIR" => data_dir.clone(),
                "MAILX_MASTER_KEY" => "ab".repeat(32),
                "MAILX_PUBLIC_ORIGIN" => PUBLIC_ORIGIN.to_owned(),
                "MAILX_BODY_ORIGIN" => BODY_ORIGIN.to_owned(),
                _ => return None,
            };
            Some(value)
        })
        .expect("test configuration is valid");
        let state = AppState::new(config).expect("app state opens");
        let app = mailx_server::api::router(Arc::clone(&state));
        Self {
            state,
            app,
            _data: data,
        }
    }

    async fn send(&self, request: Request<Body>) -> Response {
        self.app
            .clone()
            .oneshot(request)
            .await
            .expect("router answers")
    }

    async fn setup_token(&self) -> String {
        std::fs::read_to_string(self.state.setup_token_path())
            .expect("local setup token was written on first open")
            .trim()
            .to_owned()
    }

    fn with_updater(updater: Arc<mailx_server::updater::Updater>) -> Self {
        let data = tempfile::tempdir().expect("temp data dir");
        let data_dir = data.path().to_string_lossy().into_owned();
        let config = ServerConfig::from_lookup(|key| {
            let value = match key {
                "MAILX_DATA_DIR" => data_dir.clone(),
                "MAILX_MASTER_KEY" => "ab".repeat(32),
                "MAILX_PUBLIC_ORIGIN" => PUBLIC_ORIGIN.to_owned(),
                "MAILX_BODY_ORIGIN" => BODY_ORIGIN.to_owned(),
                _ => return None,
            };
            Some(value)
        })
        .expect("test configuration is valid");
        let state = AppState::with_updater(config, updater).expect("app state opens");
        let app = mailx_server::api::router(Arc::clone(&state));
        Self {
            state,
            app,
            _data: data,
        }
    }
}

#[derive(Clone)]
struct Session {
    cookie: String,
    csrf: String,
    user_id: String,
}

impl Session {
    fn cookie_header(&self) -> String {
        format!("mailx_web_session={}", self.cookie)
    }
}

async fn body_json(response: Response) -> Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body collects")
        .to_bytes();
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }))
}

fn cookie_from(response: &Response) -> String {
    let raw = response
        .headers()
        .get(header::SET_COOKIE)
        .expect("session cookie is set")
        .to_str()
        .expect("cookie is ascii");
    let (pair, _) = raw.split_once(';').unwrap_or((raw, ""));
    let (name, value) = pair.split_once('=').expect("cookie has a name and value");
    assert_eq!(name, "mailx_web_session");
    value.to_owned()
}

fn get(path: &str, session: Option<&Session>) -> Request<Body> {
    let mut builder = Request::builder().method("GET").uri(path);
    if let Some(session) = session {
        builder = builder.header(header::COOKIE, session.cookie_header());
    }
    builder.body(Body::empty()).expect("request builds")
}

fn write(
    method: &str,
    path: &str,
    session: &Session,
    csrf: Option<&str>,
    payload: Value,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, session.cookie_header())
        .header(header::ORIGIN, PUBLIC_ORIGIN)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = csrf {
        builder = builder.header("x-csrf-token", token);
    }
    builder
        .body(Body::from(payload.to_string()))
        .expect("request builds")
}

async fn setup_admin(harness: &Harness) -> Session {
    let token = harness.setup_token().await;
    let response = harness
        .send(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/local/setup")
                .header(header::ORIGIN, PUBLIC_ORIGIN)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "setupToken": token,
                        "email": "admin@example.com",
                        "displayName": "Admin",
                        "password": "correct horse battery",
                    })
                    .to_string(),
                ))
                .expect("request builds"),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = cookie_from(&response);
    let payload = body_json(response).await;
    let csrf = payload["data"]["session"]["csrfToken"]
        .as_str()
        .expect("setup returns the session CSRF token")
        .to_owned();
    let user_id = payload["data"]["session"]["user"]["id"]
        .as_str()
        .expect("setup returns the new user")
        .to_owned();
    Session {
        cookie,
        csrf,
        user_id,
    }
}

fn error_code(payload: &Value) -> &str {
    payload["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("expected an error envelope, got {payload}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probes_answer_without_a_session() {
    let harness = Harness::new();

    let health = harness.send(get("/api/v1/healthz", None)).await;
    assert_eq!(health.status(), StatusCode::OK);

    let ready = harness.send(get("/api/v1/readyz", None)).await;
    assert_eq!(ready.status(), StatusCode::OK);
    assert_eq!(body_json(ready).await["status"], "ready");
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
    let session = setup_admin(&harness).await;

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
    let session = setup_admin(&harness).await;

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
    let session = setup_admin(&harness).await;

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
async fn settings_and_runtimes_are_isolated_between_tenants() {
    let harness = Harness::new();
    let admin = setup_admin(&harness).await;

    let changed = harness
        .send(write(
            "PATCH",
            "/api/v1/settings",
            &admin,
            Some(&admin.csrf),
            json!({ "general": { "language": "en" } }),
        ))
        .await;
    assert_eq!(changed.status(), StatusCode::OK);

    // A second identity reaches the same instance through a different account.
    let (other_id, issued) = harness
        .state
        .run_auth(|auth| {
            let user_id = auth.resolve_or_provision_oidc_user(
                "sub-other",
                "other@example.com",
                "Other",
                "user",
                false,
            )?;
            let session = auth.issue_session(&user_id, "oidc")?;
            Ok((user_id, session))
        })
        .await
        .expect("second tenant and session are provisioned");
    assert_ne!(other_id, admin.user_id);
    let other = Session {
        cookie: issued.cookie_value,
        csrf: issued.csrf_token,
        user_id: other_id.clone(),
    };

    let mine = harness.send(get("/api/v1/settings", Some(&admin))).await;
    assert_eq!(body_json(mine).await["data"]["effectiveLocale"], "en");

    let theirs = harness.send(get("/api/v1/settings", Some(&other))).await;
    assert_eq!(theirs.status(), StatusCode::OK);
    assert_eq!(
        body_json(theirs).await["data"]["effectiveLocale"],
        "zh-CN",
        "the second tenant must not inherit the first tenant's settings"
    );

    // Each tenant gets its own runtime and therefore its own directory.
    let admin_rt = harness
        .state
        .tenants
        .get_or_open(&admin.user_id)
        .await
        .unwrap();
    let other_rt = harness.state.tenants.get_or_open(&other_id).await.unwrap();
    assert_ne!(admin_rt.user_dir, other_rt.user_dir);
    assert!(admin_rt.user_dir.join("mailx.sqlite3").is_file());
    assert!(other_rt.user_dir.join("mailx.sqlite3").is_file());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_rpc_commands_report_unsupported() {
    let harness = Harness::new();
    let session = setup_admin(&harness).await;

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
async fn remote_mcp_stays_unmounted_while_disabled() {
    let harness = Harness::new();

    let mcp = harness
        .send(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .expect("request builds"),
        )
        .await;
    assert_eq!(mcp.status(), StatusCode::NOT_FOUND);

    let metadata = harness
        .send(get("/.well-known/oauth-protected-resource/mcp", None))
        .await;
    assert_eq!(metadata.status(), StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn body_origin_keeps_its_isolation_headers_for_unknown_tokens() {
    let harness = Harness::new();
    let body_app = mailx_server::body_server::router(Arc::clone(&harness.state.tenants));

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
    assert!(
        csp.contains(&format!("frame-ancestors {PUBLIC_ORIGIN}")),
        "{csp}"
    );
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

#[tokio::test]
async fn oidc_callback_only_clears_tx_cookie_when_bound_state_is_consumed() {
    let data = tempfile::tempdir().expect("temp data dir");
    let data_dir = data.path().to_string_lossy().into_owned();
    let config = ServerConfig::from_lookup(|key| {
        let value = match key {
            "MAILX_DATA_DIR" => data_dir.clone(),
            "MAILX_MASTER_KEY" => "ab".repeat(32),
            "MAILX_PUBLIC_ORIGIN" => PUBLIC_ORIGIN.to_owned(),
            "MAILX_BODY_ORIGIN" => BODY_ORIGIN.to_owned(),
            "MAILX_OIDC_ISSUER" => "http://127.0.0.1:1".to_owned(),
            "MAILX_OIDC_CLIENT_ID" => "mailx-web".to_owned(),
            _ => return None,
        };
        Some(value)
    })
    .expect("oidc test config is valid");
    let state = AppState::new(config).expect("app state opens");
    let app = mailx_server::api::router(Arc::clone(&state));

    let send_callback = |uri: &str, cookie: Option<&str>| {
        let app = app.clone();
        let uri = uri.to_owned();
        let cookie = cookie.map(str::to_owned);
        async move {
            let mut builder = Request::builder().uri(uri);
            if let Some(cookie) = cookie {
                builder = builder.header(header::COOKIE, cookie);
            }
            app.oneshot(builder.body(Body::empty()).expect("request builds"))
                .await
                .expect("router answers")
        }
    };
    let clears_oidc_tx_cookie = |response: &Response| {
        response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .any(|v| {
                v.to_str().is_ok_and(|raw| {
                    raw.starts_with(&format!("{}=", mailx_server::auth::OIDC_TX_COOKIE_NAME))
                        && raw.contains("Max-Age=0")
                })
            })
    };

    state
        .run_auth(|auth| {
            auth.save_oidc_tx_bound(
                "st-live",
                "nonce-1",
                "verifier-1",
                "/?view=inbox",
                Some("browser-tok-live"),
            )
        })
        .await
        .expect("pending oidc state saves");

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
        mailx_server::auth::OIDC_TX_COOKIE_NAME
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

    let wrong_cookie = format!("{}=wrong", mailx_server::auth::OIDC_TX_COOKIE_NAME);
    let wrong_cookie_err = send_callback(
        "/api/v1/auth/oidc/callback?error=access_denied&state=st-live",
        Some(&wrong_cookie),
    )
    .await;
    assert_eq!(wrong_cookie_err.status(), StatusCode::FOUND);
    assert!(!clears_oidc_tx_cookie(&wrong_cookie_err));

    // 4. Legitimate initiating browser with matching cookie and non-empty code consumes `st-live`
    // and clears `mailx_oidc_tx`, even when downstream discovery against 127.0.0.1:1 fails.
    let consumed_resp = send_callback(
        "/api/v1/auth/oidc/callback?code=real-code&state=st-live",
        Some(&live_cookie),
    )
    .await;
    assert_eq!(consumed_resp.status(), StatusCode::FOUND);
    assert!(clears_oidc_tx_cookie(&consumed_resp));
    let replay = state
        .run_auth(|auth| auth.consume_oidc_tx_bound("st-live", Some("browser-tok-live")))
        .await
        .expect("auth query succeeds");
    assert!(replay.is_none(), "bound state must have been consumed once");

    // 5. Upstream IdP error callback carrying the matching cookie consumes the bound state and
    // clears `mailx_oidc_tx`.
    state
        .run_auth(|auth| {
            auth.save_oidc_tx_bound(
                "st-err",
                "nonce-2",
                "verifier-2",
                "/",
                Some("browser-tok-err"),
            )
        })
        .await
        .expect("second oidc state saves");
    let err_cookie = format!(
        "{}=browser-tok-err",
        mailx_server::auth::OIDC_TX_COOKIE_NAME
    );
    let matching_err = send_callback(
        "/api/v1/auth/oidc/callback?error=access_denied&state=st-err",
        Some(&err_cookie),
    )
    .await;
    assert_eq!(matching_err.status(), StatusCode::FOUND);
    assert!(clears_oidc_tx_cookie(&matching_err));
    let replay_err = state
        .run_auth(|auth| auth.consume_oidc_tx_bound("st-err", Some("browser-tok-err")))
        .await
        .expect("auth query succeeds");
    assert!(
        replay_err.is_none(),
        "upstream error with matching browser cookie must consume bound state"
    );
}

#[tokio::test]
async fn static_routes_emit_tiered_cache_control_headers() {
    let data = tempfile::tempdir().expect("temp data dir");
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
            "MAILX_PUBLIC_ORIGIN" => PUBLIC_ORIGIN.to_owned(),
            "MAILX_BODY_ORIGIN" => BODY_ORIGIN.to_owned(),
            "MAILX_REMOTE_MCP_ENABLED" => "true".to_owned(),
            "MAILX_MCP_OAUTH_MODE" => "builtin".to_owned(),
            _ => return None,
        };
        Some(value)
    })
    .expect("static cache test config is valid");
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

    let health = app.oneshot(get("/api/v1/healthz", None)).await.unwrap();
    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(cache_control(&health).as_deref(), Some("no-store"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn zero_config_single_port_auto_key_opaque_sandbox_two_step_setup_and_dynamic_origin() {
    let data = tempfile::tempdir().expect("temp data dir");
    let data_dir = data.path().to_string_lossy().into_owned();

    // Only MAILX_DATA_DIR is set: no MAILX_MASTER_KEY, no MAILX_PUBLIC_ORIGIN, no MAILX_BODY_ORIGIN.
    let config =
        ServerConfig::from_lookup(|key| (key == "MAILX_DATA_DIR").then(|| data_dir.clone()))
            .expect("zero-config server configuration succeeds");
    assert!(!config.separate_body_listener);
    assert!(!config.public_origin_explicit);
    assert!(config.body_origin.is_empty());
    assert!(data.path().join("auth").join("master.key").is_file());

    let state = AppState::new(config).expect("app state opens");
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

    // 2. Two-step anti-lockout admin setup: prepare validates token without deleting it.
    let setup_token = std::fs::read_to_string(state.setup_token_path())
        .expect("setup token exists")
        .trim()
        .to_owned();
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
                        "setupToken": setup_token,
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
    assert!(
        state.setup_token_path().is_file(),
        "setup token must remain until TOTP is verified"
    );
    let prepare_json = body_json(prepare_resp).await;
    let prepare_token = prepare_json["data"]["prepareToken"]
        .as_str()
        .unwrap()
        .to_owned();
    let totp_secret = prepare_json["data"]["totpSecret"]
        .as_str()
        .unwrap()
        .to_owned();

    // Wrong 6-digit TOTP code is rejected and keeps setup token intact.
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
                        "totpCode": "000000",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_totp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(&body_json(wrong_totp).await), "invalid_totp");
    assert!(state.setup_token_path().is_file());

    // Valid live TOTP code completes setup, consumes setup token, and sets Path=/api cookie.
    let valid_code = mailx_server::auth::totp::compute_totp_at(
        &totp_secret,
        chrono::Utc::now().timestamp().max(0) as u64,
    )
    .unwrap();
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
    let set_cookie = complete_resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(set_cookie.contains("Path=/api"), "{set_cookie}");
    assert!(
        !set_cookie.contains("Secure"),
        "LAN HTTP login omits Secure flag: {set_cookie}"
    );
    assert!(!state.setup_token_path().exists());

    let cookie = cookie_from(&complete_resp);
    let complete_json = body_json(complete_resp).await;
    let csrf = complete_json["data"]["session"]["csrfToken"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(complete_json["data"]["session"]["bodyOrigin"], "");

    // 3. Zero-config dynamic Origin checks:
    // - Same-Host HTTPS reverse-proxy / FN Connect origin succeeds.
    let fn_connect_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri("/api/v1/settings")
                .header(header::HOST, "my-nas.fnid.5ddd.com")
                .header(header::ORIGIN, "https://my-nas.fnid.5ddd.com")
                .header(header::COOKIE, format!("mailx_web_session={cookie}"))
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
                    .header(header::COOKIE, format!("mailx_web_session={cookie}"))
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

    // - Logout over HTTPS origin marks clear cookies as Secure and clears both /api and legacy /.
    let logout = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/logout")
                .header(header::HOST, "my-nas.fnid.5ddd.com")
                .header(header::ORIGIN, "https://my-nas.fnid.5ddd.com")
                .header(header::COOKIE, format!("mailx_web_session={cookie}"))
                .header("x-csrf-token", &csrf)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout.status(), StatusCode::OK);
    let clear_cookies: Vec<&str> = logout
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    assert!(
        clear_cookies
            .iter()
            .any(|c| c.contains("Path=/api") && c.contains("Secure")),
        "{clear_cookies:?}"
    );
    assert!(
        clear_cookies
            .iter()
            .any(|c| c.contains("Path=/;") && c.contains("Secure")),
        "{clear_cookies:?}"
    );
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
        tempfile::tempdir().unwrap(),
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
        "MAILX_PUBLIC_ORIGIN" => Some("https://mail.acme.test".to_owned()),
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
    let state = AppState::new(cfg).unwrap();
    let app = mailx_server::api::router(Arc::clone(&state));
    let body_app = mailx_server::body_server::router(Arc::clone(&state.tenants));

    let sess = body_json(
        app.clone()
            .oneshot(get("/api/v1/auth/session", None))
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

    let tok = std::fs::read_to_string(state.setup_token_path())
        .unwrap()
        .trim()
        .to_owned();
    let prep = body_json(app.oneshot(
        Request::builder().method("POST").uri("/api/v1/auth/local/setup/prepare")
            .header(header::ORIGIN, "https://mail.acme.test").header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"setupToken": tok, "email": "a@acme.test", "displayName": "A", "password": "StrongPassword!123"}).to_string())).unwrap(),
    ).await.unwrap()).await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updater_rpc_requires_a_session_and_reports_a_notify_only_snapshot() {
    let harness = Harness::new();

    for command in ["updater_get_state", "updater_check"] {
        let anonymous = harness
            .send(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/rpc/{command}"))
                    .header(header::ORIGIN, PUBLIC_ORIGIN)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .expect("request builds"),
            )
            .await;
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED, "{command}");
    }

    let session = setup_admin(&harness).await;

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
    let session = setup_admin(&harness).await;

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
        false,
        "0.9.7",
        manifest_fetch(Arc::clone(&calls), "0.10.0", None, None),
        mailx_core::UpdateSource::Github,
    );
    let harness = Harness::with_updater(updater);
    let session = setup_admin(&harness).await;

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
}

#[tokio::test]
async fn emails_download_attachment_streams_bytes_without_blocking_runtime_panic() {
    const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
    const PNG_HEADER: &[u8] = b"\x89PNG\r\n\x1a\n";

    let harness = Harness::new();
    let session = setup_admin(&harness).await;
    let runtime = harness
        .state
        .tenants
        .get_or_open(&session.user_id)
        .await
        .expect("tenant opens");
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

    let (email_id, attachment_id) = tokio::task::spawn_blocking(move || {
        let folder = runtime
            .core
            .create_local_folder("Attachments", None)
            .expect("local folder creates");
        runtime
            .core
            .import_local_messages(&folder.id, &[eml_path])
            .expect("eml imports");
        let page = runtime
            .core
            .list_emails(&mailx_core::mail::EmailListQuery {
                folder_id: Some(folder.id),
                ..mailx_core::mail::EmailListQuery::default()
            })
            .expect("list emails");
        let email_id = page.items[0].id.clone();
        let detail = runtime.core.get_email(&email_id).expect("email detail");
        let attachment_id = detail.attachments[0].id.clone();
        (email_id, attachment_id)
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
