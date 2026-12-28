//! Reusable HTTP fixtures for isolated server instances.

#[path = "../../src/test_support.rs"]
mod test_support;
pub(crate) use test_support::instance_dir;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::response::Response;
use chrono::Utc;
use http::Request;
use http::StatusCode;
use http::header;
use http_body_util::BodyExt;
use mailx_server::config::ServerConfig;
use mailx_server::instance_runtime::InstanceRuntime;
use mailx_server::state::AppState;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

pub(crate) const PUBLIC_ORIGIN: &str = "http://127.0.0.1:8080";
pub(crate) const BODY_ORIGIN: &str = "http://127.0.0.1:8081";
pub(crate) const PASSWORD: &str = "correct horse battery";
pub(crate) const SETUP: &str = "/api/v1/auth/local/setup";
pub(crate) const SETUP_COMPLETE: &str = "/api/v1/auth/local/setup/complete";
pub(crate) const LOGIN: &str = "/api/v1/auth/local/login";
pub(crate) const CHANGE_PASSWORD: &str = "/api/v1/auth/local/password";
pub(crate) const AUTH_DB: &str = "auth/instance.sqlite3";
pub(crate) const READYZ: &str = "/api/v1/readyz";
pub(crate) struct Harness {
    pub(crate) state: Arc<AppState>,
    pub(crate) app: Router,
    /// Keep the instance databases alive until both the router and state are dropped.
    pub(crate) data: TempDir,
}
pub(crate) fn seed_origin(config: &ServerConfig, origin: &str) {
    drop(AppState::new(config.clone()).expect("create empty instance"));
    rusqlite::Connection::open(config.data_dir.join(AUTH_DB)).unwrap()
        .execute("UPDATE instance_settings SET config_json = json_set(config_json, '$.access.publicOrigin', ?1)", [origin]).unwrap();
}

impl Harness {
    pub(crate) fn new() -> Self {
        Self::configured(&[("MAILX_BODY_ORIGIN", BODY_ORIGIN)])
    }

    pub(crate) fn configured(options: &[(&str, &str)]) -> Self {
        Self::configured_with(options, |_| {})
    }

    pub(crate) fn configured_with(
        options: &[(&str, &str)],
        prepare: impl FnOnce(&ServerConfig),
    ) -> Self {
        let data = instance_dir();
        let config = ServerConfig::from_lookup(|key| match key {
            "MAILX_DATA_DIR" => Some(data.path().to_string_lossy().into_owned()),
            "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
            _ => options
                .iter()
                .find_map(|&(name, value)| (name == key).then(|| value.to_owned())),
        })
        .expect("test configuration is valid");
        prepare(&config);
        Self::open(data, config)
    }

    pub(crate) fn open(data: TempDir, config: ServerConfig) -> Self {
        let state = AppState::new(config).expect("app state opens");
        let app = mailx_server::api::router(Arc::clone(&state));
        Self { state, app, data }
    }

    pub(crate) async fn stop(self) -> (TempDir, ServerConfig) {
        assert!(
            self.state.shutdown().await,
            "instance drains before restart"
        );
        self.into_parts()
    }

    pub(crate) fn into_parts(self) -> (TempDir, ServerConfig) {
        (self.data, self.state.config.as_ref().clone())
    }

    pub(crate) fn runtime(&self) -> Arc<InstanceRuntime> {
        self.state.ready_runtime().expect("mailbox is ready")
    }

    pub(crate) async fn send(&self, request: Request<Body>) -> Response {
        self.app
            .clone()
            .oneshot(request)
            .await
            .expect("router answers")
    }
}

#[derive(Clone)]
pub(crate) struct Session {
    pub(crate) cookie: String,
    pub(crate) name: String,
    pub(crate) csrf: String,
    pub(crate) instance_id: Uuid,
}

impl Session {
    pub(crate) fn cookie_header(&self) -> String {
        format!("{}={}", self.name, self.cookie)
    }

    pub(crate) fn post(&self, path: &str, payload: Value) -> Request<Body> {
        write("POST", path, self, Some(&self.csrf), payload)
    }
}

pub(crate) async fn body_json(response: Response) -> Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body collects")
        .to_bytes();
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }))
}

pub(crate) fn session_cookie(response: &Response) -> &str {
    let mut cookies = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().expect("cookie is ascii"))
        .filter(|raw| {
            raw.starts_with("mailx_web_session=") || raw.starts_with("__Secure-mailx_web_session=")
        });
    let raw = cookies.next().expect("session cookie");
    assert!(cookies.next().is_none(), "expected only one session cookie");
    assert!(raw.split(';').any(|attr| attr.trim() == "Path=/api"));
    raw
}

pub(crate) fn cookie_from(response: &Response) -> String {
    let raw = session_cookie(response);
    let (pair, _) = raw.split_once(';').expect("session cookie has attributes");
    let (_, value) = pair.split_once('=').expect("cookie has a name and value");
    value.to_owned()
}

pub(crate) fn get(path: &str, session: Option<&Session>) -> Request<Body> {
    let mut builder = Request::builder()
        .header(header::HOST, "127.0.0.1:8080")
        .method("GET")
        .uri(path);
    if let Some(session) = session {
        builder = builder.header(header::COOKIE, session.cookie_header());
    }
    builder.body(Body::empty()).expect("request builds")
}

pub(crate) fn write(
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
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, PUBLIC_ORIGIN)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = csrf {
        builder = builder.header("x-csrf-token", token);
    }
    builder
        .body(Body::from(payload.to_string()))
        .expect("request builds")
}

pub(crate) fn post_json(path: &str, payload: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, PUBLIC_ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(payload.to_string()))
        .expect("request builds")
}

pub(crate) fn login(mut options: Value) -> Request<Body> {
    options["email"] = json!("owner@example.test");
    if options.get("password").is_none() {
        options["password"] = json!(PASSWORD);
    }
    post_json(LOGIN, options)
}

pub(crate) fn session_instance_id(dto: &Value) -> Uuid {
    assert_eq!(dto["authenticated"], true);
    assert_eq!(dto["setupRequired"], false);
    assert!(dto.get("user").is_none());
    assert!(matches!(
        dto["loginMethod"].as_str(),
        Some("local" | "oidc")
    ));
    let owner = dto["owner"].as_object().expect("authenticated owner");
    assert_eq!(owner.len(), 3);
    assert!(owner["email"].is_string());
    assert!(owner["displayName"].is_string());
    assert!(owner["totpEnabled"].is_boolean());
    let id = dto["instanceId"]
        .as_str()
        .expect("authenticated instance ID");
    Uuid::parse_str(id).expect("instance ID is a UUID")
}

pub(crate) fn assert_anonymous_session(dto: &Value) {
    assert_eq!(dto["authenticated"], false);
    assert!(dto.get("user").is_none());
    assert!(dto.get("bodyOrigin").is_none());
    for field in [
        "owner",
        "instanceId",
        "loginMethod",
        "expiresAt",
        "csrfToken",
    ] {
        assert_eq!(dto.get(field), Some(&Value::Null), "anonymous {field}");
    }
}

impl Harness {
    pub(crate) async fn auth_data(&self, request: Request<Body>) -> Value {
        let response = self.send(request).await;
        assert_eq!(response.status(), StatusCode::OK);
        body_json(response).await["data"].take()
    }

    pub(crate) async fn issued_session(&self, request: Request<Body>) -> (Session, Value) {
        let path = request.uri().path().to_owned();
        let site = request.headers().clone();
        let peer = request
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .copied();
        let started = Utc::now().timestamp();
        let response = self.send(request).await;
        let finished = Utc::now().timestamp();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let cookie = cookie_from(&response);
        let name = session_cookie(&response)
            .split_once('=')
            .unwrap()
            .0
            .to_owned();
        let max_age: i64 = session_cookie(&response)
            .split(';')
            .find_map(|attr| attr.trim().strip_prefix("Max-Age="))
            .expect("session cookie has a lifetime")
            .parse()
            .expect("Max-Age is in seconds");
        let data = body_json(response).await["data"].take();
        let dto = if path == LOGIN {
            &data
        } else {
            &data["session"]
        };
        let deadline = dto["expiresAt"].as_i64().expect("Unix expiry in seconds");
        assert!(
            max_age > 0 && (started..=finished).contains(&(deadline - max_age)),
            "{path} returned Max-Age={max_age} for deadline {deadline} during {started}..={finished}"
        );
        if matches!(path.as_str(), LOGIN | SETUP | SETUP_COMPLETE) {
            assert_eq!(dto["loginMethod"], "local");
        }
        if matches!(path.as_str(), SETUP | SETUP_COMPLETE) {
            assert_setup_result(&data, path == SETUP_COMPLETE);
        }
        if path == CHANGE_PASSWORD {
            assert_eq!(data.as_object().unwrap().len(), 1, "expected only session");
        }
        let session = Session {
            name,
            cookie,
            csrf: dto["csrfToken"].as_str().expect("CSRF token").to_owned(),
            instance_id: session_instance_id(dto),
        };
        let mut follow = get("/api/v1/auth/session", Some(&session));
        for name in ["host", "x-forwarded-proto"] {
            if let Some(value) = site.get(name) {
                follow.headers_mut().insert(name, value.clone());
            }
        }
        if let Some(peer) = peer {
            follow.extensions_mut().insert(peer);
        }
        let current = self.auth_data(follow).await;
        assert!(
            &current == dto,
            "{path} cookie must resolve to the issued session"
        );
        (session, data)
    }

    pub(crate) async fn assert_signed_out(&self, session: Option<&Session>) {
        let dto = self.auth_data(get("/api/v1/auth/session", session)).await;
        assert_anonymous_session(&dto);
    }
}

pub(crate) fn local_setup_request(path: &str) -> Request<Body> {
    post_json(
        path,
        json!({
            "email": "owner@example.test",
            "displayName": "Owner",
            "password": PASSWORD,
        }),
    )
}

pub(crate) fn assert_setup_result(data: &Value, totp_enabled: bool) {
    assert_eq!(
        data.as_object().unwrap().len(),
        3,
        "setup returns only the session and recovery code batch"
    );
    assert_eq!(data["session"]["owner"]["totpEnabled"], totp_enabled);
    if totp_enabled {
        assert!(data["recoveryCodesVersion"].is_string());
        assert_eq!(data["recoveryCodes"].as_array().unwrap().len(), 8);
    } else {
        assert_eq!(data.get("recoveryCodesVersion"), Some(&Value::Null));
        assert_eq!(data["recoveryCodes"], json!([]));
    }
}

pub(crate) async fn setup_owner(harness: &Harness) -> Session {
    let (session, setup) = harness.issued_session(local_setup_request(SETUP)).await;
    assert_eq!(
        setup["session"]["owner"],
        json!({
            "email": "owner@example.test",
            "displayName": "Owner",
            "totpEnabled": false
        })
    );
    wait_for_ready(&harness.app).await;
    session
}

pub(crate) async fn wait_for_ready(app: &Router) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let response = app.clone().oneshot(get(READYZ, None)).await.unwrap();
            if response.status() == StatusCode::OK {
                assert_eq!(body_json(response).await["status"], "ready");
                return;
            }
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("registered mailbox becomes ready");
}
