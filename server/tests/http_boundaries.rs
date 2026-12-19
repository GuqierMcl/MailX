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
async fn declarative_web_branding_serves_versioned_custom_assets_without_js_injection_or_body_leak()
{
    let data = tempfile::tempdir().expect("temp data dir");
    let static_dir = tempfile::tempdir().expect("temp static dir");
    let custom_dir = tempfile::tempdir().expect("temp custom dir");

    std::fs::write(
        static_dir.path().join("index.html"),
        "<!doctype html>\n<html>\n  <head>\n    <link rel=\"icon\" href=\"/favicon.ico\" />\n    <link rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"/apple-touch-icon.png\" />\n    <title>MailX</title>\n  </head>\n  <body><div id=\"root\"></div></body>\n</html>",
    )
    .expect("base index writes");
    std::fs::write(static_dir.path().join("boot.css"), "body{margin:0}").expect("boot.css writes");
    std::fs::write(custom_dir.path().join("icon.webp"), b"RIFF-webp-light").expect("icon writes");
    std::fs::write(custom_dir.path().join("icon-dark.webp"), b"RIFF-webp-dark")
        .expect("dark icon writes");
    std::fs::write(custom_dir.path().join("touch.png"), b"PNG-touch").expect("touch writes");
    std::fs::write(custom_dir.path().join("og.png"), b"PNG-og").expect("og writes");

    let data_dir_str = data.path().to_string_lossy().into_owned();
    let static_dir_str = static_dir.path().to_string_lossy().into_owned();
    let custom_dir_str = custom_dir.path().to_string_lossy().into_owned();
    let launcher_url = concat!("ht", "tps://", "portal.example", "/apps");
    let launcher_json = json!([
        {
            "name": "Portal",
            "description": "统一门户",
            "descriptionEn": "Suite Portal",
            "url": launcher_url,
        }
    ])
    .to_string();

    let config = ServerConfig::from_lookup(|key| {
        let value = match key {
            "MAILX_DATA_DIR" => data_dir_str.clone(),
            "MAILX_STATIC_DIR" => static_dir_str.clone(),
            "MAILX_CUSTOM_STATIC_DIR" => custom_dir_str.clone(),
            "MAILX_MASTER_KEY" => "ab".repeat(32),
            "MAILX_PUBLIC_ORIGIN" => PUBLIC_ORIGIN.to_owned(),
            "MAILX_BODY_ORIGIN" => BODY_ORIGIN.to_owned(),
            "MAILX_REMOTE_MCP_ENABLED" => "true".to_owned(),
            "MAILX_MCP_OAUTH_MODE" => "builtin".to_owned(),
            "MAILX_BRAND_NAME" => "Acme Workspace".to_owned(),
            "MAILX_APP_TITLE" => "Acme Mail <Cloud>".to_owned(),
            "MAILX_APP_DESCRIPTION" => "Self-hosted \"Acme\" mail workspace".to_owned(),
            "MAILX_CUSTOM_ICON_URL" => "/custom/icon.webp".to_owned(),
            "MAILX_CUSTOM_ICON_DARK_URL" => "/custom/icon-dark.webp".to_owned(),
            "MAILX_CUSTOM_APPLE_TOUCH_ICON_URL" => "/custom/touch.png".to_owned(),
            "MAILX_CUSTOM_OG_IMAGE_URL" => "/custom/og.png".to_owned(),
            "MAILX_CUSTOM_LAUNCHER_LINKS" => launcher_json.clone(),
            _ => return None,
        };
        Some(value)
    })
    .expect("branded server config parses");

    let state = AppState::new(config).expect("app state opens");
    let app = mailx_server::api::router(Arc::clone(&state));
    let body_app = mailx_server::body_server::router(Arc::clone(&state.tenants));

    // 1. Session endpoint publishes declarative branding metadata with content-hashed `/custom/*` URLs.
    let session_resp = app
        .clone()
        .oneshot(get("/api/v1/auth/session", None))
        .await
        .expect("session answers");
    assert_eq!(session_resp.status(), StatusCode::OK);
    let session_json = body_json(session_resp).await;
    let branding = &session_json["data"]["branding"];
    assert_eq!(branding["brandName"], "Acme Workspace");
    assert_eq!(branding["appTitle"], "Acme Mail <Cloud>");
    let versioned_icon = branding["iconUrl"]
        .as_str()
        .expect("versioned iconUrl present");
    assert!(
        versioned_icon.starts_with("/custom/icon.webp?v="),
        "{versioned_icon}"
    );
    assert!(
        branding["iconDarkUrl"]
            .as_str()
            .is_some_and(|u| u.starts_with("/custom/icon-dark.webp?v="))
    );
    assert_eq!(branding["launcherLinks"][0]["name"], "Portal");
    assert_eq!(
        branding["launcherLinks"][0]["descriptionEn"],
        "Suite Portal"
    );

    // 2. SPA entry routes (`/`, `/index.html`, `/oauth/authorize`) serve escaped branded `<head>`
    // with `Cache-Control: no-cache` and zero injected `<script>` or `<style>` tags.
    for spa_path in ["/", "/index.html", "/oauth/authorize"] {
        let resp = app
            .clone()
            .oneshot(get(spa_path, None))
            .await
            .expect("spa route answers");
        assert_eq!(resp.status(), StatusCode::OK, "{spa_path}");
        assert_eq!(
            resp.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-cache"),
            "{spa_path}"
        );
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let html = String::from_utf8_lossy(&bytes);
        assert!(
            html.contains("<title>Acme Mail &lt;Cloud&gt;</title>"),
            "{html}"
        );
        assert!(html.contains(versioned_icon), "{html}");
        assert!(
            html.contains("rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"/custom/touch.png?v=")
        );
        assert!(html.contains("property=\"og:site_name\" content=\"Acme Workspace\""));
        assert!(!html.contains("<script"), "{html}");
        assert!(!html.contains("<style"), "{html}");
    }

    // 3. Versioned `/custom/*?v=<hash>` assets receive `immutable` caching, unversioned `/custom/*`
    // assets receive `stale-while-revalidate`, and missing `/custom/*` paths return 404 (never SPA HTML).
    let custom_ver = app
        .clone()
        .oneshot(get(versioned_icon, None))
        .await
        .expect("versioned custom asset answers");
    assert_eq!(custom_ver.status(), StatusCode::OK);
    assert_eq!(
        custom_ver
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("public, max-age=31536000, immutable")
    );
    let custom_bytes = custom_ver.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&custom_bytes[..], b"RIFF-webp-light");

    let custom_unver = app
        .clone()
        .oneshot(get("/custom/icon.webp", None))
        .await
        .expect("unversioned custom asset answers");
    assert_eq!(custom_unver.status(), StatusCode::OK);
    assert_eq!(
        custom_unver
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("public, max-age=3600, stale-while-revalidate=86400")
    );

    let custom_miss = app
        .clone()
        .oneshot(get("/custom/does-not-exist.webp", None))
        .await
        .expect("missing custom asset answers");
    assert_eq!(custom_miss.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        custom_miss
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );

    // 4. Built-in static files (`boot.css`) continue serving normally, and isolated `body_server`
    // never exposes `/custom/*`.
    let boot_css = app
        .clone()
        .oneshot(get("/boot.css", None))
        .await
        .expect("boot.css answers");
    assert_eq!(boot_css.status(), StatusCode::OK);

    let body_custom = body_app
        .oneshot(get("/custom/icon.webp", None))
        .await
        .expect("body router answers");
    assert_eq!(body_custom.status(), StatusCode::NOT_FOUND);
}
