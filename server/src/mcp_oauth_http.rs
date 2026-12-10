//! HTTP handlers for MailX's built-in MCP OAuth 2.1 Authorization Server,
//! RFC 7591 Dynamic Client Registration (DCR), interactive consent endpoints,
//! RFC 7009 token revocation, and user self-service OAuth client APIs.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::Body;
use axum::extract::{ConnectInfo, Path as AxumPath, RawQuery, State};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode, header};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::api::{
    api_err, api_ok, auth_err_response, extract_client_ip, require_authenticated_runtime,
    require_authenticated_session_only,
};
use crate::auth::mcp_oauth::{
    ADVERTISED_MCP_OAUTH_SCOPES, McpOAuthClientRecord, OAuthTokenError, normalize_mcp_oauth_scopes,
    parse_basic_client_credentials, validate_pkce_verifier,
};
use crate::auth::{AuthError, SESSION_COOKIE_NAME, extract_cookie};
use crate::config::McpOAuthMode;
use crate::state::AppState;
use mailx_core::{AppError, ErrorCode};

const MAX_OAUTH_FORM_BYTES: usize = 16 * 1024;
const MAX_DCR_BODY_BYTES: usize = 16 * 1024;
const MAX_STATE_LEN: usize = 8192;
const DCR_WINDOW: Duration = Duration::from_secs(600);
const DCR_MAX_REQUESTS_PER_IP: usize = 20;
const DCR_MAX_TRACKED_IPS: usize = 4096;
/// The token and revocation endpoints take unauthenticated requests, so they are
/// throttled per client IP as well: a refresh loop stays far below this, while a
/// flood cannot serialize the whole auth database behind one mutex.
const OAUTH_ENDPOINT_WINDOW: Duration = Duration::from_secs(60);
const OAUTH_TOKEN_REQUESTS_PER_IP: usize = 120;
const OAUTH_REVOKE_REQUESTS_PER_IP: usize = 30;
const OAUTH_MAX_TRACKED_IPS: usize = 4096;

pub struct OAuthRateLimiter {
    buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
    window: Duration,
    max_per_key: usize,
    max_tracked: usize,
}

impl OAuthRateLimiter {
    pub fn new(window: Duration, max_per_key: usize, max_tracked: usize) -> Self {
        Self {
            buckets: Mutex::new(HashMap::new()),
            window,
            max_per_key,
            max_tracked,
        }
    }

    pub fn dcr_default() -> Self {
        Self::new(DCR_WINDOW, DCR_MAX_REQUESTS_PER_IP, DCR_MAX_TRACKED_IPS)
    }

    pub fn token_endpoint() -> Self {
        Self::new(
            OAUTH_ENDPOINT_WINDOW,
            OAUTH_TOKEN_REQUESTS_PER_IP,
            OAUTH_MAX_TRACKED_IPS,
        )
    }

    pub fn revoke_endpoint() -> Self {
        Self::new(
            OAUTH_ENDPOINT_WINDOW,
            OAUTH_REVOKE_REQUESTS_PER_IP,
            OAUTH_MAX_TRACKED_IPS,
        )
    }

    fn check_and_record(&self, key: &str) -> Result<(), u64> {
        let Ok(mut guard) = self.buckets.lock() else {
            return Ok(());
        };
        let now = Instant::now();
        let cutoff = now.checked_sub(self.window).unwrap_or(now);

        if guard.len() >= self.max_tracked && !guard.contains_key(key) {
            guard.retain(|_, q| q.back().is_some_and(|&t| t > cutoff));
        }

        let bucket = guard.entry(key.to_owned()).or_default();
        while bucket.front().is_some_and(|&t| t <= cutoff) {
            bucket.pop_front();
        }
        if bucket.len() >= self.max_per_key {
            let retry_after = bucket
                .front()
                .map(|&oldest| {
                    oldest
                        .checked_add(self.window)
                        .and_then(|reset| reset.checked_duration_since(now))
                        .map_or(60, |d| d.as_secs().max(1))
                })
                .unwrap_or(60);
            return Err(retry_after);
        }
        bucket.push_back(now);
        Ok(())
    }
}

fn builtin_oauth_enabled(state: &AppState) -> bool {
    state.config.remote_mcp_enabled && state.config.mcp_oauth_mode == McpOAuthMode::Builtin
}

/// Reads at most `limit` bytes, refusing the request as soon as the body exceeds
/// it. These endpoints are reachable before authentication, so the advertised
/// limit must be enforced while streaming, not after buffering the whole body.
async fn read_oauth_body(body: Body, limit: usize) -> Result<Bytes, Box<Response>> {
    use http_body_util::BodyExt;
    match http_body_util::Limited::new(body, limit).collect().await {
        Ok(collected) => Ok(collected.to_bytes()),
        Err(_) => Err(Box::new(oauth_token_err_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Invalid OAuth request body size",
        ))),
    }
}

fn rate_limited_response(retry_after: u64) -> Response {
    let mut resp = oauth_token_err_response(
        StatusCode::TOO_MANY_REQUESTS,
        "temporarily_unavailable",
        "Too many requests; try again later",
    );
    if let Ok(hv) = header::HeaderValue::from_str(&retry_after.to_string()) {
        resp.headers_mut().insert(header::RETRY_AFTER, hv);
    }
    resp
}

fn cors_json_response(status: StatusCode, cache_control: &str, body: Value) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            "GET, POST, DELETE, OPTIONS",
        )
        .header(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            "Authorization, Content-Type, Accept, MCP-Protocol-Version, Mcp-Session-Id",
        )
        .body(Body::from(
            serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec()),
        ))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn oauth_token_err_response(status: StatusCode, err: &str, description: &str) -> Response {
    let mut resp = cors_json_response(
        status,
        "no-store",
        json!({
            "error": err,
            "error_description": description,
        }),
    );
    resp.headers_mut()
        .insert(header::PRAGMA, header::HeaderValue::from_static("no-cache"));
    if status == StatusCode::UNAUTHORIZED {
        resp.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Basic realm=\"mailx-mcp-oauth\""),
        );
    }
    resp
}

pub async fn handle_cors_preflight() -> Response {
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            "GET, POST, DELETE, OPTIONS",
        )
        .header(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            "Authorization, Content-Type, Accept, MCP-Protocol-Version, Mcp-Session-Id",
        )
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "WWW-Authenticate, Mcp-Session-Id",
        )
        .header(header::ACCESS_CONTROL_MAX_AGE, "86400")
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::NO_CONTENT.into_response())
}

pub async fn handle_well_known_not_found() -> Response {
    cors_json_response(
        StatusCode::NOT_FOUND,
        "no-store",
        json!({
            "error": "not_found",
            "error_description": "Well-known discovery resource does not exist",
        }),
    )
}

pub async fn handle_oauth_authorization_server(State(state): State<Arc<AppState>>) -> Response {
    if !builtin_oauth_enabled(&state) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let origin = &state.config.public_origin;
    let mut metadata = json!({
        "issuer": origin,
        "authorization_endpoint": format!("{origin}/oauth/authorize"),
        "token_endpoint": format!("{origin}/api/v1/mcp/oauth/token"),
        "revocation_endpoint": format!("{origin}/api/v1/mcp/oauth/revoke"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": [
            "none",
            "client_secret_basic",
            "client_secret_post"
        ],
        "code_challenge_methods_supported": ["S256"],
        "scopes_supported": ADVERTISED_MCP_OAUTH_SCOPES,
        "service_documentation": format!("{origin}/"),
    });
    if state.config.mcp_oauth_dcr_enabled
        && let Some(obj) = metadata.as_object_mut()
    {
        obj.insert(
            "registration_endpoint".to_owned(),
            Value::String(format!("{origin}/api/v1/mcp/oauth/register")),
        );
    }
    cors_json_response(StatusCode::OK, "public, max-age=300", metadata)
}

#[derive(Deserialize)]
struct DcrRegisterRequest {
    #[serde(default)]
    client_name: Option<String>,
    #[serde(default)]
    redirect_uris: Vec<String>,
    #[serde(default)]
    token_endpoint_auth_method: Option<String>,
}

pub async fn handle_dcr_register(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    connect_info: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    body: Body,
) -> Response {
    if !builtin_oauth_enabled(&state) || !state.config.mcp_oauth_dcr_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let ip = extract_client_ip(
        &headers,
        connect_info.map(|axum::extract::Extension(c)| c.0),
        &state.config,
    );
    if let Err(retry_after) = state.dcr_rate_limiter.check_and_record(&ip) {
        eprintln!("[mailx-mcp-oauth] register status=429 reason=rate_limited");
        let mut resp = oauth_token_err_response(
            StatusCode::TOO_MANY_REQUESTS,
            "invalid_request",
            "Too many client registrations; try again later",
        );
        if let Ok(hv) = header::HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, hv);
        }
        return resp;
    }

    let body = match read_oauth_body(body, MAX_DCR_BODY_BYTES).await {
        Ok(body) if !body.is_empty() => body,
        Ok(_) => {
            return oauth_token_err_response(
                StatusCode::BAD_REQUEST,
                "invalid_client_metadata",
                "Request body must be 1..=16384 bytes of JSON",
            );
        }
        Err(_) => {
            return oauth_token_err_response(
                StatusCode::BAD_REQUEST,
                "invalid_client_metadata",
                "Request body must be 1..=16384 bytes of JSON",
            );
        }
    };
    let Ok(req) = serde_json::from_slice::<DcrRegisterRequest>(&body) else {
        return oauth_token_err_response(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "Invalid JSON client registration metadata",
        );
    };

    let host_summary = req
        .redirect_uris
        .first()
        .and_then(|u| Url::parse(u.trim()).ok())
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned());

    let allowed_hosts = state.config.mcp_oauth_dcr_allowed_hosts.clone();
    match state
        .run_auth(move |auth| {
            auth.register_dcr_oauth_client(
                req.client_name.as_deref(),
                &req.redirect_uris,
                req.token_endpoint_auth_method.as_deref(),
                &allowed_hosts,
            )
        })
        .await
    {
        Ok(reg) => {
            eprintln!(
                "[mailx-mcp-oauth] register status=201 client_id={} host={} auth={}",
                reg.client_id, host_summary, reg.token_endpoint_auth_method
            );
            cors_json_response(
                StatusCode::CREATED,
                "no-store",
                serde_json::to_value(reg).unwrap_or_else(|_| json!({})),
            )
        }
        Err(AuthError::Validation(msg)) => {
            eprintln!(
                "[mailx-mcp-oauth] register status=400 host={} reason={}",
                host_summary, msg
            );
            oauth_token_err_response(StatusCode::BAD_REQUEST, "invalid_redirect_uri", &msg)
        }
        Err(AuthError::RateLimited { retry_after_secs }) => {
            eprintln!("[mailx-mcp-oauth] register status=429 reason=dcr_pool_full");
            let mut resp = oauth_token_err_response(
                StatusCode::TOO_MANY_REQUESTS,
                "invalid_request",
                "Dynamic registration capacity reached; try again later",
            );
            if let Ok(hv) = header::HeaderValue::from_str(&retry_after_secs.to_string()) {
                resp.headers_mut().insert(header::RETRY_AFTER, hv);
            }
            resp
        }
        Err(err) => {
            eprintln!(
                "[mailx-mcp-oauth] register status=500 reason={}",
                err.message()
            );
            oauth_token_err_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "Failed to register client",
            )
        }
    }
}

struct AuthorizeInput {
    client_id: String,
    redirect_uri: String,
    response_type: String,
    scope: Option<String>,
    state: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    resource: Option<String>,
}

struct ValidatedAuthorize {
    client: McpOAuthClientRecord,
    redirect_uri: String,
    redirect_host: String,
    scope: String,
    scopes: Vec<String>,
    state: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    resource: Option<String>,
}

async fn validate_authorize_request(
    state: &AppState,
    user_id: &str,
    input: AuthorizeInput,
) -> Result<ValidatedAuthorize, AuthError> {
    if !builtin_oauth_enabled(state) {
        return Err(AuthError::Validation(
            "Built-in MCP OAuth is disabled on this server".to_owned(),
        ));
    }
    let client_id = input.client_id.trim().to_owned();
    if client_id.is_empty() {
        return Err(AuthError::Validation("client_id is required".to_owned()));
    }
    let client = state
        .run_auth(move |auth| auth.get_active_mcp_oauth_client(&client_id))
        .await?
        .ok_or_else(|| AuthError::Validation("Unknown or revoked OAuth client_id".to_owned()))?;

    if client.registration_source == "manual" && client.owner_user_id.as_deref() != Some(user_id) {
        return Err(AuthError::Validation(
            "This OAuth client belongs to another MailX account".to_owned(),
        ));
    }

    if input.response_type != "code" {
        return Err(AuthError::Validation(
            "Unsupported response_type; expected 'code'".to_owned(),
        ));
    }

    let redirect_uri = input.redirect_uri;
    if redirect_uri.is_empty() || !client.redirect_uris.iter().any(|u| u == &redirect_uri) {
        return Err(AuthError::Validation(
            "redirect_uri does not match this OAuth client's registered callback".to_owned(),
        ));
    }
    let redirect_host = Url::parse(&redirect_uri)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();

    let oauth_state = input.state.filter(|s| !s.is_empty());
    if let Some(st) = oauth_state.as_deref()
        && (st.len() > MAX_STATE_LEN || st.chars().any(char::is_control))
    {
        return Err(AuthError::Validation(
            "OAuth state exceeds maximum length or contains invalid characters".to_owned(),
        ));
    }

    let normalized_scope =
        normalize_mcp_oauth_scopes(input.scope.as_deref()).map_err(AuthError::Validation)?;
    let scopes = normalized_scope
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();

    let cc = input
        .code_challenge
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let ccm = input
        .code_challenge_method
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let (code_challenge, code_challenge_method) = match (cc, ccm) {
        (Some(challenge), Some(method)) => {
            if !method.eq_ignore_ascii_case("S256") || !validate_pkce_verifier(&challenge) {
                return Err(AuthError::Validation(
                    "Only valid PKCE S256 code_challenge values are supported".to_owned(),
                ));
            }
            (Some(challenge), Some("S256".to_owned()))
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err(AuthError::Validation(
                "code_challenge and code_challenge_method must be supplied together".to_owned(),
            ));
        }
        (None, None) => {
            let dcr_client =
                client.registration_source == "dcr" && client.client_secret_hash.is_none();
            if client.is_public() || dcr_client {
                return Err(AuthError::Validation(
                    "Public and dynamically registered OAuth clients must provide PKCE S256 code_challenge".to_owned(),
                ));
            }
            (None, None)
        }
    };

    let resource = input
        .resource
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if let Some(res) = resource.as_deref() {
        let trimmed_res = res.trim_end_matches('/');
        let expected_origin = state.config.public_origin.trim_end_matches('/');
        let expected_mcp = format!("{expected_origin}/mcp");
        if res.len() > 512
            || res.chars().any(char::is_control)
            || (trimmed_res != expected_origin && trimmed_res != expected_mcp)
        {
            return Err(AuthError::Validation(
                "Invalid or unsupported resource indicator".to_owned(),
            ));
        }
    }

    Ok(ValidatedAuthorize {
        client,
        redirect_uri,
        redirect_host,
        scope: normalized_scope,
        scopes,
        state: oauth_state,
        code_challenge,
        code_challenge_method,
        resource,
    })
}

fn parse_single_query_map(raw_query: Option<&str>) -> Result<HashMap<String, String>, String> {
    let mut map = HashMap::new();
    let Some(raw) = raw_query else {
        return Ok(map);
    };
    for (k, v) in url::form_urlencoded::parse(raw.as_bytes()) {
        if map.insert(k.into_owned(), v.into_owned()).is_some() {
            return Err("Duplicate OAuth query parameter".to_owned());
        }
    }
    Ok(map)
}

pub async fn handle_authorize_context(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    RawQuery(raw_query): RawQuery,
) -> Response {
    let (session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(pair) => pair,
            Err(resp) => return resp,
        };
    let mut params = match parse_single_query_map(raw_query.as_deref()) {
        Ok(m) => m,
        Err(msg) => return auth_err_response(AuthError::Validation(msg)),
    };
    let input = AuthorizeInput {
        client_id: params.remove("client_id").unwrap_or_default(),
        redirect_uri: params.remove("redirect_uri").unwrap_or_default(),
        response_type: params.remove("response_type").unwrap_or_default(),
        scope: params.remove("scope"),
        state: params.remove("state"),
        code_challenge: params.remove("code_challenge"),
        code_challenge_method: params.remove("code_challenge_method"),
        resource: params.remove("resource"),
    };

    match validate_authorize_request(&state, &session.user.id, input).await {
        Ok(valid) => api_ok(json!({
            "clientId": valid.client.client_id,
            "clientName": valid.client.name,
            "registrationSource": valid.client.registration_source,
            "redirectUri": valid.redirect_uri,
            "redirectHost": valid.redirect_host,
            "scope": valid.scope,
            "scopes": valid.scopes,
            "state": valid.state,
            "codeChallenge": valid.code_challenge,
            "codeChallengeMethod": valid.code_challenge_method,
            "resource": valid.resource,
            "mcpEnabled": runtime.mcp_enabled(),
            "userEmail": session.user.email,
            "userDisplayName": session.user.display_name,
        })),
        Err(err) => {
            eprintln!(
                "[mailx-mcp-oauth] authorize_context status=400 reason={}",
                err.message()
            );
            auth_err_response(err)
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizeDecisionRequest {
    approve: bool,
    #[serde(default)]
    enable_mcp: Option<bool>,
    client_id: String,
    redirect_uri: String,
    response_type: String,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    code_challenge: Option<String>,
    #[serde(default)]
    code_challenge_method: Option<String>,
    #[serde(default)]
    resource: Option<String>,
}

fn append_redirect_query(base: &str, pairs: &[(&str, &str)]) -> Result<String, AuthError> {
    let mut url =
        Url::parse(base).map_err(|_| AuthError::Internal("Invalid redirect URL".to_owned()))?;
    {
        let mut query = url.query_pairs_mut();
        for (k, v) in pairs {
            query.append_pair(k, v);
        }
    }
    Ok(url.into())
}

pub async fn handle_authorize_decision(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<AuthorizeDecisionRequest>,
) -> Response {
    let (session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(pair) => pair,
            Err(resp) => return resp,
        };

    let input = AuthorizeInput {
        client_id: req.client_id,
        redirect_uri: req.redirect_uri,
        response_type: req.response_type,
        scope: req.scope,
        state: req.state,
        code_challenge: req.code_challenge,
        code_challenge_method: req.code_challenge_method,
        resource: req.resource,
    };
    let valid = match validate_authorize_request(&state, &session.user.id, input).await {
        Ok(v) => v,
        Err(err) => return auth_err_response(err),
    };

    if !req.approve {
        let mut pairs = vec![("error", "access_denied")];
        if let Some(st) = valid.state.as_deref() {
            pairs.push(("state", st));
        }
        eprintln!(
            "[mailx-mcp-oauth] authorize_decision approved=false client_id={} host={}",
            valid.client.client_id, valid.redirect_host
        );
        return match append_redirect_query(&valid.redirect_uri, &pairs) {
            Ok(redirect_to) => api_ok(json!({ "redirectTo": redirect_to })),
            Err(err) => auth_err_response(err),
        };
    }

    if req.enable_mcp.unwrap_or(false) && !runtime.mcp_enabled() {
        match runtime
            .run_settings(move |store| store.set_mcp_enabled(true))
            .await
        {
            Ok(snap) => {
                if let Ok(val) = serde_json::to_value(mailx_core::SettingsChanged {
                    revision: snap.revision,
                }) {
                    runtime.emit_sse("mailx://settings-changed", val);
                }
                let mcp_status = if state.config.remote_mcp_enabled && snap.settings.mcp.enabled {
                    json!({ "state": "running", "clients": [] })
                } else {
                    json!({ "state": "off" })
                };
                runtime.emit_sse("mailx://mcp-status-changed", mcp_status);
            }
            Err(err) => return api_err(StatusCode::INTERNAL_SERVER_ERROR, err),
        }
    }

    let ValidatedAuthorize {
        client,
        redirect_uri,
        redirect_host,
        scope,
        state: oauth_state,
        code_challenge,
        code_challenge_method,
        resource,
        ..
    } = valid;
    let has_pkce = code_challenge.is_some();
    let user_id = session.user.id;
    let (code, client_id, redirect_uri) = match state
        .run_auth(move |auth| {
            let code = auth.create_mcp_oauth_code(
                &client.client_id,
                &user_id,
                &redirect_uri,
                &scope,
                code_challenge.as_deref(),
                code_challenge_method.as_deref(),
                resource.as_deref(),
            )?;
            Ok((code, client.client_id, redirect_uri))
        })
        .await
    {
        Ok(res) => res,
        Err(err) => return auth_err_response(err),
    };

    let mut pairs = vec![("code", code.as_str())];
    if let Some(st) = oauth_state.as_deref() {
        pairs.push(("state", st));
    }
    eprintln!(
        "[mailx-mcp-oauth] authorize_decision approved=true client_id={} host={} pkce={}",
        client_id, redirect_host, has_pkce
    );
    match append_redirect_query(&redirect_uri, &pairs) {
        Ok(redirect_to) => api_ok(json!({ "redirectTo": redirect_to })),
        Err(err) => auth_err_response(err),
    }
}

fn is_form_urlencoded_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.split(';').next())
        .is_some_and(|ct| {
            ct.trim()
                .eq_ignore_ascii_case("application/x-www-form-urlencoded")
        })
}

struct ParsedOAuthForm {
    form: HashMap<String, String>,
    client_id: String,
    client_secret: Option<String>,
}

fn parse_oauth_form_and_client(
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<ParsedOAuthForm, Box<Response>> {
    if extract_cookie(headers, SESSION_COOKIE_NAME).is_some() {
        return Err(Box::new(oauth_token_err_response(
            StatusCode::UNAUTHORIZED,
            "invalid_client",
            "Token endpoint does not accept browser session cookies",
        )));
    }
    if !is_form_urlencoded_content_type(headers) {
        return Err(Box::new(oauth_token_err_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "application/x-www-form-urlencoded Content-Type required",
        )));
    }
    if body.is_empty() || body.len() > MAX_OAUTH_FORM_BYTES {
        return Err(Box::new(oauth_token_err_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Invalid OAuth form body size",
        )));
    }

    let mut form = HashMap::new();
    for (k, v) in url::form_urlencoded::parse(body) {
        form.insert(k.into_owned(), v.into_owned());
    }

    let auth_headers: Vec<&str> = headers
        .get_all(header::AUTHORIZATION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    if auth_headers.len() > 1 {
        return Err(Box::new(oauth_token_err_response(
            StatusCode::UNAUTHORIZED,
            "invalid_client",
            "Duplicate Authorization header",
        )));
    }

    let mut client_id = form
        .get("client_id")
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let mut client_secret = form.get("client_secret").cloned().filter(|s| !s.is_empty());

    if let Some(auth_val) = auth_headers.first() {
        let Some((basic_id, basic_secret)) = parse_basic_client_credentials(auth_val) else {
            return Err(Box::new(oauth_token_err_response(
                StatusCode::UNAUTHORIZED,
                "invalid_client",
                "Invalid HTTP Basic client credentials",
            )));
        };
        if (!client_id.is_empty() && client_id != basic_id)
            || client_secret
                .as_deref()
                .is_some_and(|form_secret| form_secret != basic_secret)
        {
            return Err(Box::new(oauth_token_err_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Conflicting Basic and form client credentials",
            )));
        }
        client_id = basic_id;
        client_secret = Some(basic_secret).filter(|s| !s.is_empty());
    }

    Ok(ParsedOAuthForm {
        form,
        client_id,
        client_secret,
    })
}

fn map_oauth_token_error(err: OAuthTokenError) -> Response {
    match err {
        OAuthTokenError::InvalidClient => oauth_token_err_response(
            StatusCode::UNAUTHORIZED,
            "invalid_client",
            "Client authentication failed",
        ),
        OAuthTokenError::InvalidGrant => oauth_token_err_response(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "Authorization code, PKCE verifier, or refresh token rejected",
        ),
        OAuthTokenError::InvalidRequest(msg) => {
            oauth_token_err_response(StatusCode::BAD_REQUEST, "invalid_request", &msg)
        }
        OAuthTokenError::InvalidScope => oauth_token_err_response(
            StatusCode::BAD_REQUEST,
            "invalid_scope",
            "Requested scope exceeds granted scope",
        ),
        OAuthTokenError::AccountDisabled => oauth_token_err_response(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "Account has been disabled",
        ),
        OAuthTokenError::Internal(_) => oauth_token_err_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "server_error",
            "OAuth token exchange unavailable",
        ),
    }
}

pub async fn handle_token(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    connect_info: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    body: Body,
) -> Response {
    if !builtin_oauth_enabled(&state) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let ip = extract_client_ip(
        &headers,
        connect_info.map(|axum::extract::Extension(c)| c.0),
        &state.config,
    );
    if let Err(retry_after) = state.oauth_token_rate_limiter.check_and_record(&ip) {
        return rate_limited_response(retry_after);
    }
    let body = match read_oauth_body(body, MAX_OAUTH_FORM_BYTES).await {
        Ok(body) => body,
        Err(resp) => return *resp,
    };
    let ParsedOAuthForm {
        mut form,
        client_id,
        client_secret,
    } = match parse_oauth_form_and_client(&headers, &body) {
        Ok(parsed) => parsed,
        Err(resp) => return *resp,
    };

    let grant_type = form.remove("grant_type").unwrap_or_default();
    if !matches!(grant_type.as_str(), "authorization_code" | "refresh_token") {
        eprintln!(
            "[mailx-mcp-oauth] token grant={grant_type} status=400 reason=unsupported_grant_type"
        );
        return oauth_token_err_response(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            "Supported grant_types: authorization_code, refresh_token",
        );
    }

    let auth_client_id = client_id.clone();
    let client = match state
        .run_oauth_auth(move |auth| {
            auth.authenticate_mcp_oauth_client(&auth_client_id, client_secret.as_deref())
        })
        .await
    {
        Ok(c) => c,
        Err(err) => {
            eprintln!(
                "[mailx-mcp-oauth] token grant={grant_type} client_id={} status=401 reason=invalid_client",
                client_id
            );
            return map_oauth_token_error(err);
        }
    };

    let res = match grant_type.as_str() {
        "authorization_code" => {
            let code = form.remove("code").unwrap_or_default().trim().to_owned();
            let redirect_uri = form.remove("redirect_uri").unwrap_or_default();
            let verifier = form.remove("code_verifier");
            let resource = form
                .remove("resource")
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let expected_origin = state.config.public_origin.trim_end_matches('/');
            let expected_mcp = format!("{expected_origin}/mcp");
            if let Some(res) = resource.as_deref()
                && res.trim_end_matches('/') != expected_origin
                && res.trim_end_matches('/') != expected_mcp
            {
                Err(OAuthTokenError::InvalidRequest(
                    "Unsupported resource indicator".to_owned(),
                ))
            } else if code.is_empty() || redirect_uri.is_empty() {
                Err(OAuthTokenError::InvalidRequest(
                    "code and redirect_uri are required".to_owned(),
                ))
            } else {
                let client_id = client.client_id.clone();
                state
                    .run_oauth_auth(move |auth| {
                        auth.consume_mcp_oauth_code_with_resource(
                            &code,
                            &client_id,
                            &redirect_uri,
                            verifier.as_deref(),
                            resource.as_deref(),
                        )
                    })
                    .await
            }
        }
        "refresh_token" => {
            let token = form
                .remove("refresh_token")
                .unwrap_or_default()
                .trim()
                .to_owned();
            let scope = form.remove("scope");
            if token.is_empty() {
                Err(OAuthTokenError::InvalidRequest(
                    "refresh_token is required".to_owned(),
                ))
            } else {
                let client_id = client.client_id.clone();
                state
                    .run_oauth_auth(move |auth| {
                        auth.exchange_mcp_oauth_refresh_token(&token, &client_id, scope.as_deref())
                    })
                    .await
            }
        }
        _ => unreachable!(),
    };

    match res {
        Ok(issued) => {
            eprintln!(
                "[mailx-mcp-oauth] token grant={grant_type} client_id={} status=200 user_id={}",
                client.client_id, issued.user_id
            );
            let mut body = json!({
                "access_token": issued.access_token,
                "token_type": "Bearer",
                "expires_in": issued.expires_in,
                "scope": issued.scope,
            });
            // RFC 6749 §5.1: only include a refresh token when one was issued.
            if let Some(refresh_token) = issued.refresh_token {
                body["refresh_token"] = json!(refresh_token);
            }
            let mut resp = cors_json_response(StatusCode::OK, "no-store", body);
            resp.headers_mut()
                .insert(header::PRAGMA, header::HeaderValue::from_static("no-cache"));
            resp
        }
        Err(err) => {
            eprintln!(
                "[mailx-mcp-oauth] token grant={grant_type} client_id={} status=400 err={err:?}",
                client.client_id
            );
            map_oauth_token_error(err)
        }
    }
}

pub async fn handle_revoke(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    connect_info: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    body: Body,
) -> Response {
    if !builtin_oauth_enabled(&state) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let ip = extract_client_ip(
        &headers,
        connect_info.map(|axum::extract::Extension(c)| c.0),
        &state.config,
    );
    if let Err(retry_after) = state.oauth_revoke_rate_limiter.check_and_record(&ip) {
        return rate_limited_response(retry_after);
    }
    let body = match read_oauth_body(body, MAX_OAUTH_FORM_BYTES).await {
        Ok(body) => body,
        Err(resp) => return *resp,
    };
    let ParsedOAuthForm {
        mut form,
        client_id,
        client_secret,
    } = match parse_oauth_form_and_client(&headers, &body) {
        Ok(parsed) => parsed,
        Err(resp) => return *resp,
    };

    let client = match state
        .run_oauth_auth(move |auth| {
            auth.authenticate_mcp_oauth_client(&client_id, client_secret.as_deref())
        })
        .await
    {
        Ok(c) => c,
        Err(err) => return map_oauth_token_error(err),
    };

    let client_id = if let Some(raw_token) = form.remove("token") {
        // Use the id `authenticate_mcp_oauth_client` accepted (it trims); the
        // raw form value may carry whitespace and would match no row.
        match state
            .run_auth(move |auth| {
                auth.revoke_mcp_oauth_token(&raw_token, &client.client_id)?;
                Ok(client.client_id)
            })
            .await
        {
            Ok(client_id) => client_id,
            Err(err) => {
                return oauth_token_err_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "server_error",
                    &err.message(),
                );
            }
        }
    } else {
        client.client_id
    };

    eprintln!("[mailx-mcp-oauth] revoke client_id={client_id} status=200");
    cors_json_response(StatusCode::OK, "no-store", json!({}))
}

pub async fn handle_list_user_clients(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::GET, &headers).await {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    let user_id = session.user.id;
    match state
        .run_auth(move |auth| auth.list_user_mcp_oauth_clients(&user_id))
        .await
    {
        Ok(clients) => api_ok(json!({
            "endpoint": format!("{}/mcp", state.config.public_origin),
            "authorizationServerUrl": state.config.public_origin,
            "enabled": state.config.remote_mcp_enabled,
            "oauthMode": state.config.mcp_oauth_mode.as_str(),
            "dcrEnabled": builtin_oauth_enabled(&state) && state.config.mcp_oauth_dcr_enabled,
            "clients": clients,
        })),
        Err(e) => auth_err_response(e),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateUserOAuthClientRequest {
    name: String,
    redirect_uris: Vec<String>,
}

pub async fn handle_create_user_client(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateUserOAuthClientRequest>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    if !builtin_oauth_enabled(&state) {
        return api_err(
            StatusCode::BAD_REQUEST,
            AppError::new(ErrorCode::Unsupported),
        );
    }
    let user_id = session.user.id;
    match state
        .run_auth(move |auth| {
            auth.create_user_mcp_oauth_client(&user_id, &req.name, &req.redirect_uris)
        })
        .await
    {
        Ok(created) => api_ok(created),
        Err(e) => auth_err_response(e),
    }
}

pub async fn handle_revoke_user_client(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(client_id): AxumPath<String>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::DELETE, &headers).await
    {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    let user_id = session.user.id;
    match state
        .run_auth(move |auth| auth.revoke_user_mcp_oauth_client(&user_id, &client_id))
        .await
    {
        Ok(revoked) => api_ok(json!({ "revoked": revoked })),
        Err(e) => auth_err_response(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api;
    use crate::auth::oidc::pkce_s256_challenge;
    use crate::auth::{CreatedSession, SESSION_COOKIE_NAME};
    use crate::config::ServerConfig;
    use axum::http::Request;
    use base64::Engine as _;
    use tempfile::TempDir;
    use tower::ServiceExt;

    const PUBLIC_ORIGIN: &str = "https://mail.example.test";

    fn builtin_state(data_dir: &std::path::Path) -> Arc<AppState> {
        let dir = data_dir.to_string_lossy().into_owned();
        let cfg = ServerConfig::from_lookup(move |k| match k {
            "MAILX_DATA_DIR" => Some(dir.clone()),
            "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
            "MAILX_PUBLIC_ORIGIN" => Some(PUBLIC_ORIGIN.to_owned()),
            "MAILX_REMOTE_MCP_ENABLED" | "MAILX_MCP_OAUTH_DCR_ENABLED" => Some("true".to_owned()),
            "MAILX_MCP_OAUTH_MODE" => Some("builtin".to_owned()),
            "MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS" => {
                Some("oauth-redirect.googleusercontent.com".to_owned())
            }
            _ => None,
        })
        .unwrap();
        AppState::new(cfg).unwrap()
    }

    async fn create_session_for(
        state: &Arc<AppState>,
        sub: &str,
        email: &str,
    ) -> (String, CreatedSession) {
        let sub = sub.to_owned();
        let email = email.to_owned();
        let sess = state
            .run_auth(move |auth| auth.login_or_provision_oidc(&sub, &email, &email, "user", None))
            .await
            .unwrap();
        let uid = sess.user.id.clone();
        (uid, sess)
    }

    async fn body_json(resp: Response) -> Value {
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn json_req(
        method: Method,
        uri: &str,
        session: Option<&CreatedSession>,
        payload: Option<Value>,
    ) -> Request<Body> {
        let mut b = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::ORIGIN, PUBLIC_ORIGIN);
        if let Some(s) = session {
            b = b
                .header(
                    header::COOKIE,
                    format!("{SESSION_COOKIE_NAME}={}", s.cookie_value),
                )
                .header("x-csrf-token", &s.csrf_token);
        }
        let body = if let Some(val) = payload {
            b = b.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(&val).unwrap())
        } else {
            Body::empty()
        };
        b.body(body).unwrap()
    }

    fn form_req(uri: &str, basic: Option<(&str, &str)>, pairs: &[(&str, &str)]) -> Request<Body> {
        let mut b = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        if let Some((cid, sec)) = basic {
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{cid}:{sec}").as_bytes());
            b = b.header(header::AUTHORIZATION, format!("Basic {encoded}"));
        }
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in pairs {
            ser.append_pair(k, v);
        }
        b.body(Body::from(ser.finish())).unwrap()
    }

    fn mcp_init(bearer: &str) -> Request<Body> {
        Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {
                        "protocolVersion": "2025-03-26",
                        "clientInfo": { "name": "test" }
                    }
                }))
                .unwrap(),
            ))
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn builtin_discovery_and_unknown_well_known_behave_per_rfc() {
        let dir = TempDir::new().unwrap();
        let state = builtin_state(dir.path());
        let app = api::router(Arc::clone(&state));

        let pr = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/.well-known/oauth-protected-resource/mcp")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pr.status(), StatusCode::OK);
        let pr_body = body_json(pr).await;
        assert_eq!(pr_body["authorization_servers"], json!([PUBLIC_ORIGIN]));
        assert_eq!(
            pr_body["scopes_supported"],
            json!(["mcp:tools", "offline_access"])
        );

        let as_meta = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/.well-known/oauth-authorization-server")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(as_meta.status(), StatusCode::OK);
        assert_eq!(
            as_meta
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .unwrap(),
            "*"
        );
        let meta_body = body_json(as_meta).await;
        assert_eq!(meta_body["issuer"], PUBLIC_ORIGIN);
        assert_eq!(
            meta_body["authorization_endpoint"],
            format!("{PUBLIC_ORIGIN}/oauth/authorize")
        );
        assert_eq!(
            meta_body["token_endpoint"],
            format!("{PUBLIC_ORIGIN}/api/v1/mcp/oauth/token")
        );
        assert_eq!(
            meta_body["registration_endpoint"],
            format!("{PUBLIC_ORIGIN}/api/v1/mcp/oauth/register")
        );

        let unknown = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/.well-known/openid-configuration")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

        let options = app
            .oneshot(
                Request::builder()
                    .method(Method::OPTIONS)
                    .uri("/api/v1/mcp/oauth/register")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(options.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            options
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .unwrap(),
            "*"
        );
    }

    #[tokio::test]
    async fn dcr_rejects_registration_if_any_redirect_host_is_outside_the_allowlist() {
        let dir = TempDir::new().unwrap();
        let app = api::router(builtin_state(dir.path()));
        let response = app
            .oneshot(json_req(
                Method::POST,
                "/oauth/register",
                None,
                Some(json!({
                    "redirect_uris": [
                        "https://oauth-redirect.googleusercontent.com/r/allowed",
                        "https://sub.oauth-redirect.googleusercontent.com/r/denied"
                    ]
                })),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body_json(response).await["error"], "invalid_redirect_uri");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dcr_authorize_auto_enable_mcp_token_refresh_replay_and_revoke() {
        let dir = TempDir::new().unwrap();
        let state = builtin_state(dir.path());
        let (uid, session) = create_session_for(&state, "alice-sub", "alice@example.test").await;
        let app = api::router(Arc::clone(&state));

        let redirect_uri = "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-1";
        let reg_resp = app
            .clone()
            .oneshot(json_req(
                Method::POST,
                "/api/v1/mcp/oauth/register",
                None,
                Some(json!({
                    "client_name": "Gemini Cloud MCP",
                    "redirect_uris": [redirect_uri],
                    "token_endpoint_auth_method": "none"
                })),
            ))
            .await
            .unwrap();
        assert_eq!(reg_resp.status(), StatusCode::CREATED);
        let reg = body_json(reg_resp).await;
        let client_id = reg["client_id"].as_str().unwrap().to_owned();

        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let mut qs = url::form_urlencoded::Serializer::new(String::new());
        qs.append_pair("client_id", &client_id);
        qs.append_pair("redirect_uri", redirect_uri);
        qs.append_pair("response_type", "code");
        qs.append_pair("scope", "openid profile mcp:tools offline_access");
        qs.append_pair("state", "opaque-state-123");
        qs.append_pair("code_challenge", &challenge);
        qs.append_pair("code_challenge_method", "S256");

        let ctx_resp = app
            .clone()
            .oneshot(json_req(
                Method::GET,
                &format!("/api/v1/mcp/oauth/authorize-context?{}", qs.finish()),
                Some(&session),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(ctx_resp.status(), StatusCode::OK);
        let ctx_body = body_json(ctx_resp).await;
        assert_eq!(ctx_body["data"]["mcpEnabled"], false);
        assert_eq!(ctx_body["data"]["clientName"], "Gemini Cloud MCP");

        let dec_resp = app
            .clone()
            .oneshot(json_req(
                Method::POST,
                "/api/v1/mcp/oauth/authorize-decision",
                Some(&session),
                Some(json!({
                    "approve": true,
                    "enableMcp": true,
                    "clientId": client_id,
                    "redirectUri": redirect_uri,
                    "responseType": "code",
                    "scope": "openid profile mcp:tools offline_access",
                    "state": "opaque-state-123",
                    "codeChallenge": challenge,
                    "codeChallengeMethod": "S256"
                })),
            ))
            .await
            .unwrap();
        assert_eq!(dec_resp.status(), StatusCode::OK);
        let redirect_to = body_json(dec_resp).await["data"]["redirectTo"]
            .as_str()
            .unwrap()
            .to_owned();
        let parsed = Url::parse(&redirect_to).unwrap();
        let code = parsed
            .query_pairs()
            .find(|(k, _)| k == "code")
            .unwrap()
            .1
            .into_owned();
        assert_eq!(
            parsed.query_pairs().find(|(k, _)| k == "state").unwrap().1,
            "opaque-state-123"
        );
        assert!(state.tenants.get_or_open(&uid).await.unwrap().mcp_enabled());

        let tok_resp = app
            .clone()
            .oneshot(form_req(
                "/api/v1/mcp/oauth/token",
                None,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("client_id", &client_id),
                    ("redirect_uri", redirect_uri),
                    ("code_verifier", verifier),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(tok_resp.status(), StatusCode::OK);
        let tok_body = body_json(tok_resp).await;
        let access_1 = tok_body["access_token"].as_str().unwrap().to_owned();
        let refresh_1 = tok_body["refresh_token"].as_str().unwrap().to_owned();

        let mcp_ok = app.clone().oneshot(mcp_init(&access_1)).await.unwrap();
        assert_eq!(mcp_ok.status(), StatusCode::OK);

        // Refresh rotates tokens.
        let rot_resp = app
            .clone()
            .oneshot(form_req(
                "/api/v1/mcp/oauth/token",
                None,
                &[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", &refresh_1),
                    ("client_id", &client_id),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(rot_resp.status(), StatusCode::OK);
        let rot_body = body_json(rot_resp).await;
        let access_2 = rot_body["access_token"].as_str().unwrap().to_owned();

        // Replaying old refresh token revokes the entire token family.
        let replay = app
            .clone()
            .oneshot(form_req(
                "/api/v1/mcp/oauth/token",
                None,
                &[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", &refresh_1),
                    ("client_id", &client_id),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(replay.status(), StatusCode::BAD_REQUEST);

        let revoked_mcp = app.clone().oneshot(mcp_init(&access_2)).await.unwrap();
        assert_eq!(revoked_mcp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn public_oauth_clients_require_s256_pkce_and_resource_binding() {
        let dir = TempDir::new().unwrap();
        let state = builtin_state(dir.path());
        let (_uid, session) = create_session_for(&state, "pkce-sub", "pkce@example.test").await;
        let app = api::router(Arc::clone(&state));
        let redirect_uri = "https://oauth-redirect.googleusercontent.com/r/pkce-test";

        let reg_resp = app
            .clone()
            .oneshot(json_req(
                Method::POST,
                "/api/v1/mcp/oauth/register",
                None,
                Some(json!({
                    "client_name": "PKCE Test",
                    "redirect_uris": [redirect_uri],
                    "token_endpoint_auth_method": "none"
                })),
            ))
            .await
            .unwrap();
        assert_eq!(reg_resp.status(), StatusCode::CREATED);
        let client_id = body_json(reg_resp).await["client_id"]
            .as_str()
            .unwrap()
            .to_owned();

        let missing_pkce = app
            .clone()
            .oneshot(json_req(
                Method::GET,
                &format!(
                    "/api/v1/mcp/oauth/authorize-context?client_id={}&redirect_uri={}&response_type=code",
                    url::form_urlencoded::byte_serialize(client_id.as_bytes()).collect::<String>(),
                    url::form_urlencoded::byte_serialize(redirect_uri.as_bytes())
                        .collect::<String>(),
                ),
                Some(&session),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(missing_pkce.status(), StatusCode::BAD_REQUEST);

        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let resource = format!("{PUBLIC_ORIGIN}/mcp");
        let mut qs = url::form_urlencoded::Serializer::new(String::new());
        qs.append_pair("client_id", &client_id);
        qs.append_pair("redirect_uri", redirect_uri);
        qs.append_pair("response_type", "code");
        qs.append_pair("scope", "mcp:tools");
        qs.append_pair("code_challenge", &challenge);
        qs.append_pair("code_challenge_method", "S256");
        qs.append_pair("resource", &resource);
        assert_eq!(
            app.clone()
                .oneshot(json_req(
                    Method::GET,
                    &format!("/api/v1/mcp/oauth/authorize-context?{}", qs.finish()),
                    Some(&session),
                    None,
                ))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );

        let wrong_resource = app
            .clone()
            .oneshot(json_req(
                Method::GET,
                &format!(
                    "/api/v1/mcp/oauth/authorize-context?client_id={}&redirect_uri={}&response_type=code&code_challenge={}&code_challenge_method=S256&resource={}",
                    url::form_urlencoded::byte_serialize(client_id.as_bytes()).collect::<String>(),
                    url::form_urlencoded::byte_serialize(redirect_uri.as_bytes())
                        .collect::<String>(),
                    challenge,
                    url::form_urlencoded::byte_serialize(b"https://other.example/mcp")
                        .collect::<String>(),
                ),
                Some(&session),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(wrong_resource.status(), StatusCode::BAD_REQUEST);

        let decision = app
            .clone()
            .oneshot(json_req(
                Method::POST,
                "/api/v1/mcp/oauth/authorize-decision",
                Some(&session),
                Some(json!({
                    "approve": true,
                    "enableMcp": true,
                    "clientId": client_id,
                    "redirectUri": redirect_uri,
                    "responseType": "code",
                    "scope": "mcp:tools",
                    "codeChallenge": challenge,
                    "codeChallengeMethod": "S256",
                    "resource": resource
                })),
            ))
            .await
            .unwrap();
        assert_eq!(decision.status(), StatusCode::OK);
        let redirect_to = body_json(decision).await["data"]["redirectTo"]
            .as_str()
            .unwrap()
            .to_owned();
        let code = Url::parse(&redirect_to)
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == "code")
            .unwrap()
            .1
            .into_owned();

        let mismatched_resource = app
            .clone()
            .oneshot(form_req(
                "/api/v1/mcp/oauth/token",
                None,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("client_id", &client_id),
                    ("redirect_uri", redirect_uri),
                    ("code_verifier", verifier),
                    ("resource", "https://other.example/mcp"),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(mismatched_resource.status(), StatusCode::BAD_REQUEST);

        let exchanged = app
            .clone()
            .oneshot(form_req(
                "/api/v1/mcp/oauth/token",
                None,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("client_id", &client_id),
                    ("redirect_uri", redirect_uri),
                    ("code_verifier", verifier),
                    ("resource", &resource),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(exchanged.status(), StatusCode::OK);

        // Authorizing with `resource` also allows omitting `resource` on token exchange.
        let decision_omit = app
            .clone()
            .oneshot(json_req(
                Method::POST,
                "/api/v1/mcp/oauth/authorize-decision",
                Some(&session),
                Some(json!({
                    "approve": true,
                    "enableMcp": true,
                    "clientId": client_id,
                    "redirectUri": redirect_uri,
                    "responseType": "code",
                    "scope": "mcp:tools",
                    "codeChallenge": challenge,
                    "codeChallengeMethod": "S256",
                    "resource": resource
                })),
            ))
            .await
            .unwrap();
        assert_eq!(decision_omit.status(), StatusCode::OK);
        let code_omit = Url::parse(
            body_json(decision_omit).await["data"]["redirectTo"]
                .as_str()
                .unwrap(),
        )
        .unwrap()
        .query_pairs()
        .find(|(key, _)| key == "code")
        .unwrap()
        .1
        .into_owned();
        let exchanged_without_resource = app
            .clone()
            .oneshot(form_req(
                "/api/v1/mcp/oauth/token",
                None,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code_omit),
                    ("client_id", &client_id),
                    ("redirect_uri", redirect_uri),
                    ("code_verifier", verifier),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(exchanged_without_resource.status(), StatusCode::OK);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn self_service_manual_client_enforces_owner_and_revokes_cleanly() {
        let dir = TempDir::new().unwrap();
        let state = builtin_state(dir.path());
        let (_uid_a, sess_a) = create_session_for(&state, "alice-sub", "alice@example.test").await;
        let (_uid_b, sess_b) = create_session_for(&state, "bob-sub", "bob@example.test").await;
        let app = api::router(Arc::clone(&state));

        let redirect_uri = "https://oauth-redirect.googleusercontent.com/r/manual-test";
        let create_resp = app
            .clone()
            .oneshot(json_req(
                Method::POST,
                "/api/v1/auth/mcp-oauth/clients",
                Some(&sess_a),
                Some(json!({
                    "name": "My Custom Cloud MCP",
                    "redirectUris": [redirect_uri]
                })),
            ))
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::OK);
        let created = body_json(create_resp).await;
        let client_id = created["data"]["clientId"].as_str().unwrap().to_owned();
        let client_secret = created["data"]["clientSecret"].as_str().unwrap().to_owned();

        // Bob cannot authorize Alice's private manual OAuth client.
        let cross_ctx = app
            .clone()
            .oneshot(json_req(
                Method::GET,
                &format!(
                    "/api/v1/mcp/oauth/authorize-context?client_id={}&redirect_uri={}&response_type=code",
                    url::form_urlencoded::byte_serialize(client_id.as_bytes()).collect::<String>(),
                    url::form_urlencoded::byte_serialize(redirect_uri.as_bytes()).collect::<String>(),
                ),
                Some(&sess_b),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(cross_ctx.status(), StatusCode::BAD_REQUEST);

        // Alice approves confidential client flow without PKCE.
        let dec_resp = app
            .clone()
            .oneshot(json_req(
                Method::POST,
                "/api/v1/mcp/oauth/authorize-decision",
                Some(&sess_a),
                Some(json!({
                    "approve": true,
                    "enableMcp": true,
                    "clientId": client_id,
                    "redirectUri": redirect_uri,
                    "responseType": "code",
                    "state": "s-manual"
                })),
            ))
            .await
            .unwrap();
        assert_eq!(dec_resp.status(), StatusCode::OK);
        let redirect_to = body_json(dec_resp).await["data"]["redirectTo"]
            .as_str()
            .unwrap()
            .to_owned();
        let code = Url::parse(&redirect_to)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "code")
            .unwrap()
            .1
            .into_owned();

        // Basic header + matching client_id in form body must succeed.
        let tok_resp = app
            .clone()
            .oneshot(form_req(
                "/api/v1/mcp/oauth/token",
                Some((&client_id, &client_secret)),
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("client_id", &client_id),
                    ("redirect_uri", redirect_uri),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(tok_resp.status(), StatusCode::OK);
        let access_token = body_json(tok_resp).await["access_token"]
            .as_str()
            .unwrap()
            .to_owned();

        assert_eq!(
            app.clone()
                .oneshot(mcp_init(&access_token))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );

        let list_resp = app
            .clone()
            .oneshot(json_req(
                Method::GET,
                "/api/v1/auth/mcp-oauth/clients",
                Some(&sess_a),
                None,
            ))
            .await
            .unwrap();
        let list_body = body_json(list_resp).await;
        assert_eq!(list_body["data"]["clients"].as_array().unwrap().len(), 1);
        assert!(
            list_body["data"]["clients"][0]["activeTokenCount"]
                .as_u64()
                .unwrap()
                >= 2
        );

        let del_resp = app
            .clone()
            .oneshot(json_req(
                Method::DELETE,
                &format!("/api/v1/auth/mcp-oauth/clients/{client_id}"),
                Some(&sess_a),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::OK);
        assert_eq!(body_json(del_resp).await["data"]["revoked"], true);

        assert_eq!(
            app.clone()
                .oneshot(mcp_init(&access_token))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn oauth_authorize_spa_route_returns_http_200_with_static_dir() {
        let dir = TempDir::new().unwrap();
        let data_dir = dir.path().join("data");
        let static_dir = dir.path().join("static");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&static_dir).unwrap();
        std::fs::write(
            static_dir.join("index.html"),
            "<!doctype html><html><body><div id=\"root\"></div></body></html>",
        )
        .unwrap();

        let data_str = data_dir.to_string_lossy().into_owned();
        let static_str = static_dir.to_string_lossy().into_owned();
        let config = |remote_enabled| {
            ServerConfig::from_lookup(|k| match k {
                "MAILX_DATA_DIR" => Some(data_str.clone()),
                "MAILX_STATIC_DIR" => Some(static_str.clone()),
                "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
                "MAILX_PUBLIC_ORIGIN" => Some(PUBLIC_ORIGIN.to_owned()),
                "MAILX_REMOTE_MCP_ENABLED" if remote_enabled => Some("true".to_owned()),
                "MAILX_MCP_OAUTH_MODE" if remote_enabled => Some("builtin".to_owned()),
                _ => None,
            })
            .unwrap()
        };

        let app = api::router(AppState::new(config(false)).unwrap());
        for (method, uri) in [
            (Method::GET, "/mcp"),
            (Method::POST, "/mcp"),
            (Method::OPTIONS, "/mcp"),
            (Method::GET, "/oauth/authorize"),
            (Method::POST, "/oauth/register"),
            (Method::OPTIONS, "/api/v1/mcp/oauth/register"),
            (Method::GET, "/.well-known/oauth-protected-resource/mcp"),
            (Method::OPTIONS, "/.well-known/oauth-authorization-server"),
        ] {
            let response = app
                .clone()
                .oneshot(json_req(method, uri, None, None))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        }
        let session = app
            .oneshot(json_req(Method::GET, "/api/v1/auth/session", None, None))
            .await
            .unwrap();
        let session = body_json(session).await;
        assert_eq!(session["data"]["remoteMcpEnabled"], false);
        assert_eq!(session["data"]["mcpOAuthMode"], "disabled");
        assert_eq!(session["data"]["mcpOAuthDcrEnabled"], false);
        assert_eq!(session["data"]["allowPrivateOutbound"], false);
        assert_eq!(session["data"]["allowCustomProxies"], false);

        let app = api::router(AppState::new(config(true)).unwrap());
        let registration = app
            .clone()
            .oneshot(json_req(Method::OPTIONS, "/oauth/register", None, None))
            .await
            .unwrap();
        assert_eq!(registration.status(), StatusCode::NOT_FOUND);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/oauth/authorize?client_id=test&response_type=code")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let html = String::from_utf8_lossy(&bytes);
        assert!(html.contains("<div id=\"root\"></div>"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn token_endpoint_allows_matching_basic_and_form_secret_and_rejects_mismatch() {
        let dir = TempDir::new().unwrap();
        let state = builtin_state(dir.path());
        let (_uid, sess) = create_session_for(&state, "both-sub", "both@example.test").await;
        let app = api::router(Arc::clone(&state));
        let redirect_uri = "https://oauth-redirect.googleusercontent.com/r/both-secret";

        let created = body_json(
            app.clone()
                .oneshot(json_req(
                    Method::POST,
                    "/api/v1/auth/mcp-oauth/clients",
                    Some(&sess),
                    Some(json!({
                        "name": "Dual Credential Client",
                        "redirectUris": [redirect_uri]
                    })),
                ))
                .await
                .unwrap(),
        )
        .await;
        let client_id = created["data"]["clientId"].as_str().unwrap().to_owned();
        let client_secret = created["data"]["clientSecret"].as_str().unwrap().to_owned();

        let dec = body_json(
            app.clone()
                .oneshot(json_req(
                    Method::POST,
                    "/api/v1/mcp/oauth/authorize-decision",
                    Some(&sess),
                    Some(json!({
                        "approve": true,
                        "enableMcp": true,
                        "clientId": client_id,
                        "redirectUri": redirect_uri,
                        "responseType": "code"
                    })),
                ))
                .await
                .unwrap(),
        )
        .await;
        let code = Url::parse(dec["data"]["redirectTo"].as_str().unwrap())
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "code")
            .unwrap()
            .1
            .into_owned();

        let mismatch = app
            .clone()
            .oneshot(form_req(
                "/api/v1/mcp/oauth/token",
                Some((&client_id, &client_secret)),
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("client_id", &client_id),
                    ("client_secret", "wrong-form-secret"),
                    ("redirect_uri", redirect_uri),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(mismatch.status(), StatusCode::BAD_REQUEST);

        let matching = app
            .oneshot(form_req(
                "/api/v1/mcp/oauth/token",
                Some((&client_id, &client_secret)),
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("client_id", &client_id),
                    ("client_secret", &client_secret),
                    ("redirect_uri", redirect_uri),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(matching.status(), StatusCode::OK);
    }
}
