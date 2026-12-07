//! Main HTTP API router (`/api/v1/*`), SSE event stream (`/api/v1/events`),
//! Remote MCP mount (`/mcp`), and SPA static asset serving.

pub mod rpc;

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Multipart, Path as AxumPath, Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post};
use bytes::Bytes;
use futures_util::StreamExt;
use http::{HeaderMap, Method, StatusCode, header};
use mailx_core::{
    ActionItemExportInput, ActionItemKind, ActionItemStatus, AddAttachmentRequest, ApiResult,
    AppError, CreateAccountRequest, CreateDraftRequest, EmailListQuery, ErrorCode,
    MAX_SIGNATURE_IMAGE_BYTES, MAX_TEMPLATE_ATTACHMENT_BYTES, SettingsPatch, StartupStatus,
    UpdateDraftRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_stream::wrappers::BroadcastStream;
use tower_http::services::{ServeDir, ServeFile};
use uuid::Uuid;

use crate::auth::{
    AuthError, AuthSessionResponse, CreateMcpTokenRequest, LocalLoginRequest, LocalSetupRequest,
    LocalSetupResult, OIDC_TX_COOKIE_NAME, SESSION_COOKIE_NAME, ValidatedSession,
    build_clear_oidc_tx_cookie, build_clear_session_cookie, build_oidc_tx_set_cookie,
    build_session_set_cookie, extract_cookie, random_url_token, verify_csrf_and_origin,
};
use crate::mcp_http;
use crate::mcp_oauth_http;
use crate::state::AppState;
use crate::tenant_manager::{TenantError, UserRuntime};

const MAX_UPLOAD_BODY_BYTES: usize = 64 * 1024 * 1024;

pub fn router(state: Arc<AppState>) -> Router {
    let api_router = Router::new()
        .route("/api/v1/healthz", get(healthz))
        .route("/api/v1/readyz", get(readyz))
        // Auth & Session
        .route("/api/v1/auth/session", get(auth_session))
        .route("/api/v1/auth/logout", post(auth_logout))
        .route("/api/v1/auth/oidc/login", get(auth_oidc_login))
        .route("/api/v1/auth/oidc/callback", get(auth_oidc_callback))
        .route("/api/v1/auth/local/setup", post(auth_local_setup))
        .route("/api/v1/auth/local/login", post(auth_local_login))
        .route("/api/v1/auth/totp/status", get(auth_totp_status))
        .route(
            "/api/v1/auth/totp/recovery-codes/regenerate",
            post(auth_totp_regenerate),
        )
        .route(
            "/api/v1/auth/mcp-tokens",
            get(auth_list_mcp_tokens).post(auth_create_mcp_token),
        )
        .route(
            "/api/v1/auth/mcp-tokens/{token_id}",
            delete(auth_revoke_mcp_token),
        )
        .route(
            "/api/v1/auth/mcp-oauth/clients",
            get(mcp_oauth_http::handle_list_user_clients)
                .post(mcp_oauth_http::handle_create_user_client),
        )
        .route(
            "/api/v1/auth/mcp-oauth/clients/{client_id}",
            delete(mcp_oauth_http::handle_revoke_user_client),
        )
        // SSE real-time events
        .route("/api/v1/events", get(sse_events))
        // Startup & Settings
        .route("/api/v1/startup", get(startup_status))
        .route("/api/v1/startup/retry", post(startup_retry))
        .route(
            "/api/v1/settings",
            get(settings_get).patch(settings_patch).post(settings_patch),
        )
        // Accounts & OAuth callback
        .route("/api/v1/accounts", get(accounts_list).post(accounts_create))
        .route(
            "/api/v1/accounts/oauth/callback",
            get(accounts_oauth_callback),
        )
        // Drafts, Attachments & Inline Images
        .route("/api/v1/drafts", get(drafts_list).post(drafts_create))
        .route(
            "/api/v1/drafts/{id}",
            get(drafts_get).patch(drafts_patch).delete(drafts_delete),
        )
        .route(
            "/api/v1/drafts/{id}/attachments",
            post(drafts_upload_attachments),
        )
        .route(
            "/api/v1/drafts/{id}/inline-images",
            post(drafts_upload_inline_images),
        )
        .route(
            "/api/v1/drafts/{id}/inline-images/{attachment_id}",
            get(drafts_inline_image_preview),
        )
        // Emails, Body sandbox token issuance & Attachment streaming download
        .route("/api/v1/emails", get(emails_list))
        .route("/api/v1/emails/query", post(emails_query))
        .route("/api/v1/emails/{id}", get(emails_get))
        .route("/api/v1/emails/{id}/export", get(emails_export_local))
        .route("/api/v1/folders/{id}/export", get(folders_export_local))
        .route("/api/v1/folders/{id}/import", post(folders_import_local))
        .route(
            "/api/v1/emails/{id}/body/prepare",
            post(emails_prepare_body),
        )
        .route(
            "/api/v1/emails/{id}/body/release",
            post(emails_release_body),
        )
        .route(
            "/api/v1/emails/{id}/attachments/{attachment_id}/download",
            get(emails_download_attachment),
        )
        .route(
            "/api/v1/emails/{id}/attachments/archive",
            post(emails_download_attachment_archive),
        )
        // Calendar ICS download & Signature / Template staged binary endpoints
        .route("/api/v1/action-items/ics", post(action_items_download_ics))
        .route("/api/v1/signatures/images", post(signatures_upload_images))
        .route(
            "/api/v1/signatures/images/{image_id}",
            get(signatures_image_preview),
        )
        .route(
            "/api/v1/templates/attachments",
            post(templates_upload_attachments),
        )
        .route(
            "/api/v1/templates/images/{image_id}",
            get(templates_image_preview),
        )
        // Complete typed RPC surface covering every `MailxClient` operation
        .route("/api/v1/rpc/{command}", post(rpc_dispatch))
        .route("/oauth", any(not_found))
        .route("/oauth/{*rest}", any(not_found))
        .route("/api/v1/mcp/oauth/{*rest}", any(not_found))
        .route(
            "/.well-known/{*rest}",
            any(mcp_oauth_http::handle_well_known_not_found),
        );

    let mut api_router = if state.config.remote_mcp_enabled {
        api_router
            .route(
                "/mcp",
                post(mcp_http::handle_post)
                    .get(mcp_http::handle_get)
                    .delete(mcp_http::handle_delete)
                    .options(mcp_oauth_http::handle_cors_preflight),
            )
            .route(
                "/.well-known/oauth-protected-resource",
                get(mcp_http::handle_oauth_protected_resource)
                    .options(mcp_oauth_http::handle_cors_preflight),
            )
            .route(
                "/.well-known/oauth-protected-resource/mcp",
                get(mcp_http::handle_oauth_protected_resource)
                    .options(mcp_oauth_http::handle_cors_preflight),
            )
    } else {
        api_router.route("/mcp", any(not_found))
    };
    let builtin = state.config.remote_mcp_enabled
        && state.config.mcp_oauth_mode == crate::config::McpOAuthMode::Builtin;
    if builtin {
        api_router = api_router
            .route(
                "/.well-known/oauth-authorization-server",
                get(mcp_oauth_http::handle_oauth_authorization_server)
                    .options(mcp_oauth_http::handle_cors_preflight),
            )
            .route(
                "/.well-known/oauth-authorization-server/mcp",
                get(mcp_oauth_http::handle_oauth_authorization_server)
                    .options(mcp_oauth_http::handle_cors_preflight),
            )
            .route(
                "/api/v1/mcp/oauth/authorize-context",
                get(mcp_oauth_http::handle_authorize_context),
            )
            .route(
                "/api/v1/mcp/oauth/authorize-decision",
                post(mcp_oauth_http::handle_authorize_decision),
            )
            .route(
                "/api/v1/mcp/oauth/token",
                post(mcp_oauth_http::handle_token).options(mcp_oauth_http::handle_cors_preflight),
            )
            .route(
                "/api/v1/mcp/oauth/revoke",
                post(mcp_oauth_http::handle_revoke).options(mcp_oauth_http::handle_cors_preflight),
            );
        if state.config.mcp_oauth_dcr_enabled {
            api_router = api_router
                .route(
                    "/api/v1/mcp/oauth/register",
                    post(mcp_oauth_http::handle_dcr_register)
                        .options(mcp_oauth_http::handle_cors_preflight),
                )
                .route(
                    "/oauth/register",
                    post(mcp_oauth_http::handle_dcr_register)
                        .options(mcp_oauth_http::handle_cors_preflight),
                );
        }
    }

    let api_router = api_router
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BODY_BYTES))
        .with_state(Arc::clone(&state));
    if let Some(static_dir) = &state.config.static_dir {
        let index_file = static_dir.join("index.html");
        let spa_service = ServeDir::new(static_dir).not_found_service(ServeFile::new(&index_file));
        let api_router = if builtin {
            api_router.route_service("/oauth/authorize", ServeFile::new(&index_file))
        } else {
            api_router
        };
        api_router.fallback_service(spa_service)
    } else {
        api_router
    }
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

pub(crate) fn api_ok<T: Serialize>(data: T) -> Response {
    let wrapped = ApiResult::from_result(Ok(data), Uuid::new_v4().hyphenated().to_string());
    let mut resp = Json(wrapped).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    resp
}

pub(crate) fn api_err(status: StatusCode, error: AppError) -> Response {
    let wrapped =
        ApiResult::<Value>::from_result(Err(error), Uuid::new_v4().hyphenated().to_string());
    let mut resp = (status, Json(wrapped)).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    resp
}

pub(crate) fn auth_err_response(err: AuthError) -> Response {
    let status = match err {
        AuthError::Unauthenticated | AuthError::InvalidCredentials | AuthError::InvalidTotp => {
            StatusCode::UNAUTHORIZED
        }
        AuthError::TotpRequired => StatusCode::UNAUTHORIZED,
        AuthError::CsrfInvalid | AuthError::AccountDisabled | AuthError::InvalidSetupToken => {
            StatusCode::FORBIDDEN
        }
        AuthError::SetupUnavailable => StatusCode::CONFLICT,
        AuthError::RateLimited { .. } => StatusCode::TOO_MANY_REQUESTS,
        AuthError::Validation(_) => StatusCode::BAD_REQUEST,
        AuthError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let mut resp = (
        status,
        Json(json!({
            "ok": false,
            "requestId": Uuid::new_v4().hyphenated().to_string(),
            "error": {
                "code": err.code(),
                "message": err.message(),
                "field": null,
            }
        })),
    )
        .into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    resp
}

fn tenant_err_response(err: TenantError) -> Response {
    match err {
        TenantError::ServerBusy | TenantError::ShuttingDown => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "ok": false,
                "requestId": Uuid::new_v4().hyphenated().to_string(),
                "error": {
                    "code": "server_busy",
                    "message": "Server is at active tenant capacity or shutting down.",
                    "field": null,
                }
            })),
        )
            .into_response(),
        other => api_err(StatusCode::BAD_REQUEST, other.into_app_error()),
    }
}

pub(crate) async fn require_authenticated_runtime(
    state: &AppState,
    method: &Method,
    headers: &HeaderMap,
) -> Result<(ValidatedSession, Arc<UserRuntime>), Response> {
    let Some(raw_cookie) = extract_cookie(headers, SESSION_COOKIE_NAME) else {
        return Err(auth_err_response(AuthError::Unauthenticated));
    };
    let session = state
        .auth
        .validate_session(&raw_cookie)
        .map_err(auth_err_response)?
        .ok_or_else(|| auth_err_response(AuthError::Unauthenticated))?;

    verify_csrf_and_origin(
        method,
        headers,
        &state.config.public_origin,
        Some(&session.csrf_token),
    )
    .map_err(auth_err_response)?;

    let runtime = state
        .tenants
        .get_or_open(&session.user.id)
        .await
        .map_err(tenant_err_response)?;
    Ok((session, runtime))
}

pub(crate) fn require_authenticated_session_only(
    state: &AppState,
    method: &Method,
    headers: &HeaderMap,
) -> Result<ValidatedSession, Box<Response>> {
    let Some(raw_cookie) = extract_cookie(headers, SESSION_COOKIE_NAME) else {
        return Err(Box::new(auth_err_response(AuthError::Unauthenticated)));
    };
    let session = state
        .auth
        .validate_session(&raw_cookie)
        .map_err(|e| Box::new(auth_err_response(e)))?
        .ok_or_else(|| Box::new(auth_err_response(AuthError::Unauthenticated)))?;

    verify_csrf_and_origin(
        method,
        headers,
        &state.config.public_origin,
        Some(&session.csrf_token),
    )
    .map_err(|e| Box::new(auth_err_response(e)))?;

    Ok(session)
}

fn build_session_dto(
    state: &AppState,
    session: Option<&ValidatedSession>,
) -> Result<AuthSessionResponse, AuthError> {
    let local_enabled = state.config.auth_mode.allows_local();
    let oidc_enabled = state.oidc.is_some();
    let setup_required = local_enabled && !state.auth.has_local_admin()?;
    Ok(AuthSessionResponse {
        authenticated: session.is_some(),
        auth_mode: state.config.auth_mode.as_str().to_owned(),
        oidc_enabled,
        oidc_provider_name: state.config.oidc.as_ref().map(|c| c.provider_name.clone()),
        local_enabled,
        setup_required,
        remote_mcp_enabled: state.config.remote_mcp_enabled,
        mcp_oauth_mode: if state.config.remote_mcp_enabled {
            state.config.mcp_oauth_mode.as_str()
        } else {
            "disabled"
        },
        mcp_oauth_dcr_enabled: state.config.mcp_oauth_dcr_enabled,
        mcp_oauth_dcr_allowed_hosts: session
            .map(|_| state.config.mcp_oauth_dcr_allowed_hosts.clone())
            .unwrap_or_default(),
        allow_private_outbound: state.config.allow_private_outbound,
        allowed_private_hosts: session
            .map(|_| state.config.allowed_private_hosts.clone())
            .unwrap_or_default(),
        allow_custom_proxies: state.config.allow_custom_proxies,
        body_origin: state.config.body_origin.clone(),
        csrf_token: session.map(|s| s.csrf_token.clone()),
        user: session.map(|s| s.user.clone()),
    })
}

// ---------------------------------------------------------------------------
// Health & Readiness
// ---------------------------------------------------------------------------

async fn healthz() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "ok": true, "status": "healthy" })),
    )
}

async fn readyz(State(state): State<Arc<AppState>>) -> Response {
    match state.auth.ready_check() {
        Ok(()) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({ "ok": true, "status": "ready" })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({ "ok": false, "status": "unready" })),
        )
            .into_response(),
    }
}

// ---------------------------------------------------------------------------
// Authentication, OIDC, Local + TOTP, MCP Tokens
// ---------------------------------------------------------------------------

async fn auth_session(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let validated = match extract_cookie(&headers, SESSION_COOKIE_NAME) {
        Some(cookie) => match state.auth.validate_session(&cookie) {
            Ok(s) => s,
            Err(e) => return auth_err_response(e),
        },
        None => None,
    };
    match build_session_dto(&state, validated.as_ref()) {
        Ok(dto) => api_ok(dto),
        Err(e) => auth_err_response(e),
    }
}

async fn auth_logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers) {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    if let Some(raw_cookie) = extract_cookie(&headers, SESSION_COOKIE_NAME) {
        let _ = state.auth.revoke_session_cookie(&raw_cookie);
    }
    // Revoke any prepared body tokens only if the tenant runtime is currently loaded in memory.
    if let Some(rt) = state.tenants.get_if_open(&session.user.id) {
        rt.body_store.revoke_all();
    }
    let mut resp = api_ok(json!({ "loggedOut": true }));
    if let Ok(hv) =
        header::HeaderValue::from_str(&build_clear_session_cookie(state.config.cookie_secure))
    {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

#[derive(Deserialize, Default)]
struct OidcLoginQuery {
    #[serde(default)]
    return_to: Option<String>,
}

fn redirect_found(location: &str) -> Response {
    (
        StatusCode::FOUND,
        [
            (header::LOCATION, location),
            (header::CACHE_CONTROL, "no-store"),
        ],
    )
        .into_response()
}

async fn auth_oidc_login(
    State(state): State<Arc<AppState>>,
    Query(query): Query<OidcLoginQuery>,
) -> Response {
    let Some(oidc) = state.oidc.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "ok": false, "error": { "code": "oidc_disabled", "message": "OIDC login is not configured" } })),
        )
            .into_response();
    };
    let browser_token = match random_url_token(32) {
        Ok(tok) => tok,
        Err(msg) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": { "code": "internal", "message": msg } })),
            )
                .into_response();
        }
    };
    match oidc
        .begin_login_bound(
            &state.auth,
            query.return_to.as_deref(),
            Some(&browser_token),
        )
        .await
    {
        Ok(redirect_url) => {
            let mut resp = redirect_found(&redirect_url);
            let tx_cookie = build_oidc_tx_set_cookie(&browser_token, state.config.cookie_secure);
            if let Ok(hv) = header::HeaderValue::from_str(&tx_cookie) {
                resp.headers_mut().append(header::SET_COOKIE, hv);
            }
            resp
        }
        Err(msg) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "ok": false, "error": { "code": "oidc_unavailable", "message": msg } })),
        )
            .into_response(),
    }
}

#[derive(Deserialize, Default)]
struct OidcCallbackQuery {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

fn attach_clear_oidc_tx_cookie(mut resp: Response, secure: bool) -> Response {
    if let Ok(hv) = header::HeaderValue::from_str(&build_clear_oidc_tx_cookie(secure)) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

async fn auth_oidc_callback(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<OidcCallbackQuery>,
) -> Response {
    let Some(oidc) = state.oidc.as_ref() else {
        return redirect_found("/?auth_error=oidc_disabled");
    };

    let browser_token = extract_cookie(&headers, OIDC_TX_COOKIE_NAME);

    // Consume state even on upstream error so pending transaction cannot be replayed.
    if let Some(err_code) = query.error.as_deref().filter(|s| !s.is_empty()) {
        if let Some(st) = query.state.as_deref() {
            let _ = state
                .auth
                .consume_oidc_tx_bound(st, browser_token.as_deref());
        }
        let encoded_query = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("auth_error", err_code);
            form.finish()
        };
        let _ = &query.error_description;
        return attach_clear_oidc_tx_cookie(
            redirect_found(&format!("/?{encoded_query}")),
            state.config.cookie_secure,
        );
    }

    let raw_code = query.code.as_deref().unwrap_or("");
    let raw_state = query.state.as_deref().unwrap_or("");
    let verified = match oidc
        .complete_callback_bound(&state.auth, raw_code, raw_state, browser_token.as_deref())
        .await
    {
        Ok(v) => v,
        Err(_) => {
            return attach_clear_oidc_tx_cookie(
                redirect_found("/?auth_error=oidc_verification_failed"),
                state.config.cookie_secure,
            );
        }
    };

    let prev_cookie = extract_cookie(&headers, SESSION_COOKIE_NAME);
    let created = match state.auth.login_or_provision_oidc(
        &verified.subject,
        &verified.email,
        &verified.display_name,
        &verified.role,
        prev_cookie.as_deref(),
    ) {
        Ok(s) => s,
        Err(AuthError::AccountDisabled) => {
            return attach_clear_oidc_tx_cookie(
                redirect_found("/?auth_error=account_disabled"),
                state.config.cookie_secure,
            );
        }
        Err(_) => {
            return attach_clear_oidc_tx_cookie(
                redirect_found("/?auth_error=oidc_login_failed"),
                state.config.cookie_secure,
            );
        }
    };

    // Eagerly initialize the user's isolated runtime directory (`mailx.sqlite3`, etc.) on login.
    if state.tenants.get_or_open(&created.user.id).await.is_err() {
        return attach_clear_oidc_tx_cookie(
            redirect_found("/?auth_error=server_busy"),
            state.config.cookie_secure,
        );
    }

    let cookie_header =
        build_session_set_cookie(&created.cookie_value, state.config.cookie_secure, 12 * 3600);
    let mut resp = attach_clear_oidc_tx_cookie(
        redirect_found(&verified.return_to),
        state.config.cookie_secure,
    );
    if let Ok(hv) = header::HeaderValue::from_str(&cookie_header) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

async fn auth_local_setup(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<LocalSetupRequest>,
) -> Response {
    if !state.config.auth_mode.allows_local() {
        return auth_err_response(AuthError::SetupUnavailable);
    }
    if let Err(e) =
        verify_csrf_and_origin(&Method::POST, &headers, &state.config.public_origin, None)
    {
        return auth_err_response(e);
    }
    let (created, totp_secret, otpauth_uri, recovery_codes) = match state.auth.setup_local_admin(
        &req.setup_token,
        &req.email,
        &req.display_name,
        &req.password,
        "MailX",
    ) {
        Ok(res) => res,
        Err(e) => return auth_err_response(e),
    };

    if let Err(e) = state.tenants.get_or_open(&created.user.id).await {
        return tenant_err_response(e);
    }

    let validated = ValidatedSession {
        csrf_token: created.csrf_token.clone(),
        user: created.user.clone(),
    };
    let session_dto = match build_session_dto(&state, Some(&validated)) {
        Ok(d) => d,
        Err(e) => return auth_err_response(e),
    };

    let mut resp = api_ok(LocalSetupResult {
        session: session_dto,
        totp_secret,
        otpauth_uri,
        recovery_codes,
    });
    let cookie_header =
        build_session_set_cookie(&created.cookie_value, state.config.cookie_secure, 12 * 3600);
    if let Ok(hv) = header::HeaderValue::from_str(&cookie_header) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

pub(crate) fn extract_client_ip(
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    config: &crate::config::ServerConfig,
) -> String {
    let Some(peer_addr) = peer else {
        return "unknown".to_owned();
    };
    if config.is_trusted_proxy(peer_addr.ip())
        && let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
    {
        let parsed_ips: Vec<std::net::IpAddr> = xff
            .split(',')
            .filter_map(|hop| hop.trim().parse::<std::net::IpAddr>().ok())
            .collect();
        if let Some(untrusted_hop) = parsed_ips
            .iter()
            .rev()
            .copied()
            .find(|ip| !config.is_trusted_proxy(*ip))
        {
            return untrusted_hop.to_string();
        }
        if let Some(first_hop) = parsed_ips.first().copied() {
            return first_hop.to_string();
        }
    }
    peer_addr.ip().to_string()
}

async fn auth_local_login(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<LocalLoginRequest>,
) -> Response {
    if !state.config.auth_mode.allows_local() {
        return auth_err_response(AuthError::InvalidCredentials);
    }
    if let Err(e) =
        verify_csrf_and_origin(&Method::POST, &headers, &state.config.public_origin, None)
    {
        return auth_err_response(e);
    }
    let client_ip = extract_client_ip(&headers, Some(peer), &state.config);
    let prev_cookie = extract_cookie(&headers, SESSION_COOKIE_NAME);

    let created = match state.auth.login_local(
        &req.email,
        &req.password,
        req.totp_code.as_deref(),
        &client_ip,
        prev_cookie.as_deref(),
    ) {
        Ok(s) => s,
        Err(e) => return auth_err_response(e),
    };

    if let Err(e) = state.tenants.get_or_open(&created.user.id).await {
        return tenant_err_response(e);
    }

    let validated = ValidatedSession {
        csrf_token: created.csrf_token.clone(),
        user: created.user.clone(),
    };
    let session_dto = match build_session_dto(&state, Some(&validated)) {
        Ok(d) => d,
        Err(e) => return auth_err_response(e),
    };

    let mut resp = api_ok(session_dto);
    let cookie_header =
        build_session_set_cookie(&created.cookie_value, state.config.cookie_secure, 12 * 3600);
    if let Ok(hv) = header::HeaderValue::from_str(&cookie_header) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

async fn auth_totp_status(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::GET, &headers) {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    match state.auth.remaining_recovery_code_count(&session.user.id) {
        Ok(remaining) => api_ok(json!({
            "totpEnabled": session.user.totp_enabled,
            "remainingRecoveryCodes": remaining,
        })),
        Err(e) => auth_err_response(e),
    }
}

async fn auth_totp_regenerate(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers) {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    if !session.user.totp_enabled {
        return api_err(
            StatusCode::BAD_REQUEST,
            AppError::new(ErrorCode::Unsupported),
        );
    }
    match state.auth.regenerate_totp_recovery_codes(&session.user.id) {
        Ok(codes) => api_ok(json!({ "recoveryCodes": codes })),
        Err(e) => auth_err_response(e),
    }
}

async fn auth_list_mcp_tokens(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::GET, &headers) {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    match state.auth.list_mcp_tokens(&session.user.id) {
        Ok(tokens) => api_ok(json!({
            "endpoint": format!("{}/mcp", state.config.public_origin),
            "enabled": state.config.remote_mcp_enabled,
            "tokens": tokens,
        })),
        Err(e) => auth_err_response(e),
    }
}

async fn auth_create_mcp_token(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateMcpTokenRequest>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers) {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    match state
        .auth
        .create_mcp_token(&session.user.id, &req.name, req.ttl_days)
    {
        Ok(created) => api_ok(created),
        Err(e) => auth_err_response(e),
    }
}

async fn auth_revoke_mcp_token(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(token_id): AxumPath<String>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::DELETE, &headers) {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    match state.auth.revoke_mcp_token(&session.user.id, &token_id) {
        Ok(revoked) => api_ok(json!({ "revoked": revoked })),
        Err(e) => auth_err_response(e),
    }
}

// ---------------------------------------------------------------------------
// SSE Real-Time Event Stream (`/api/v1/events`)
// ---------------------------------------------------------------------------

async fn sse_events(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(pair) => pair,
            Err(resp) => return resp,
        };

    let reconnected = headers.contains_key("last-event-id");
    let rt_owned = Arc::clone(&runtime);
    let (rx, sse_guard) = rt_owned.subscribe_sse();

    let initial_data = json!({
        "reconnected": reconnected,
        "userId": rt_owned.user_id,
    });
    let initial_event = futures_util::stream::once(async move {
        Ok::<Event, Infallible>(
            Event::default()
                .event("ready")
                .data(initial_data.to_string()),
        )
    });

    let broadcast_events = BroadcastStream::new(rx).map(move |item| {
        let _keep_alive = (&rt_owned, &sse_guard);
        match item {
            Ok(payload) => {
                let envelope = json!({
                    "event": payload.event,
                    "payload": payload.data,
                });
                Ok::<Event, Infallible>(
                    Event::default()
                        .id(payload.id.to_string())
                        .event("mailx-state")
                        .data(envelope.to_string()),
                )
            }
            Err(_) => {
                Ok::<Event, Infallible>(Event::default().event("resync").data(r#"{"lagged":true}"#))
            }
        }
    });

    let mut resp = Sse::new(initial_event.chain(broadcast_events))
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        )
        .into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache, no-store"),
    );
    resp.headers_mut()
        .insert("x-accel-buffering", header::HeaderValue::from_static("no"));
    resp
}

// ---------------------------------------------------------------------------
// Core REST Endpoints (`/api/v1/startup`, `/settings`, `/accounts`, `/drafts`, `/emails`, ...)
// ---------------------------------------------------------------------------

async fn startup_status(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let (_session, _runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    api_ok(StartupStatus::Ready { revision: 1 })
}

async fn startup_retry(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let (_session, _runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    api_ok(StartupStatus::Ready { revision: 1 })
}

async fn settings_get(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime.run_settings(|s| s.get()).await {
        Ok(snap) => api_ok(snap),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn settings_patch(
    State(state): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    Json(patch_req): Json<SettingsPatch>,
) -> Response {
    let (_session, runtime) = match require_authenticated_runtime(&state, &method, &headers).await {
        Ok(p) => p,
        Err(r) => return r,
    };
    match rpc::apply_settings_patch(&runtime, patch_req).await {
        Ok(snap) => api_ok(snap),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn accounts_list(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime.run_blocking(|core| core.accounts_list()).await {
        Ok(list) => api_ok(list),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn accounts_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateAccountRequest>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime
        .run_blocking(move |core| core.create_account(req))
        .await
    {
        Ok(acc) => api_ok(acc),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn accounts_oauth_callback() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>MailX OAuth</title></head><body><p>Authorization complete. You may close this tab and return to MailX.</p><script>window.close();</script></body></html>",
    )
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct DraftsListQuery {
    #[serde(default)]
    account_id: Option<String>,
}

async fn drafts_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<DraftsListQuery>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let acc = query.account_id;
    match runtime
        .run_blocking(move |core| core.draft_list(acc.as_deref()))
        .await
    {
        Ok(list) => api_ok(list),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn drafts_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateDraftRequest>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let default_account = runtime
        .run_settings(|s| s.get())
        .await
        .map(|snap| snap.settings.compose.default_account_id)
        .unwrap_or_default();
    match runtime
        .run_blocking(move |core| core.draft_create(req, &default_account))
        .await
    {
        Ok(draft) => api_ok(draft),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn drafts_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime.run_blocking(move |core| core.get_draft(&id)).await {
        Ok(draft) => api_ok(draft),
        Err(err) => api_err(
            if err.code == ErrorCode::NotFound {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            },
            err,
        ),
    }
}

async fn drafts_patch(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(mut req): Json<UpdateDraftRequest>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::PATCH, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    req.id = id;
    match runtime
        .run_blocking(move |core| core.draft_update(req))
        .await
    {
        Ok(draft) => api_ok(draft),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn drafts_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::DELETE, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime
        .run_blocking(move |core| core.draft_delete(&id))
        .await
    {
        Ok(()) => api_ok(Value::Null),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ExpectedRevisionQuery {
    expected_revision: u32,
}

async fn drafts_upload_attachments(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(draft_id): AxumPath<String>,
    Query(query): Query<ExpectedRevisionQuery>,
    mut multipart: Multipart,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let mut files = Vec::new();
    while let Ok(Some(field)) = multipart.next_field().await {
        let file_name = field
            .file_name()
            .map(str::to_owned)
            .unwrap_or_else(|| "attachment.bin".to_owned());
        let Ok(data) = field.bytes().await else {
            return api_err(StatusCode::BAD_REQUEST, AppError::validation("files"));
        };
        files.push((file_name, data.to_vec()));
    }
    if files.is_empty() {
        return api_err(StatusCode::BAD_REQUEST, AppError::validation("files"));
    }
    let expected_revision = query.expected_revision;
    let res = runtime
        .run_blocking(move |core| {
            let mut rev = expected_revision;
            let mut latest = None;
            for (file_name, bytes) in files {
                let added = core.add_attachment(
                    AddAttachmentRequest {
                        draft_id: draft_id.clone(),
                        expected_revision: rev,
                        file_name,
                    },
                    &bytes,
                )?;
                rev = added.revision;
                latest = Some(added);
            }
            latest.ok_or_else(|| AppError::validation("files"))
        })
        .await;
    match res {
        Ok(draft) => api_ok(draft),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn drafts_upload_inline_images(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(draft_id): AxumPath<String>,
    Query(query): Query<ExpectedRevisionQuery>,
    req: axum::extract::Request,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    if content_type.starts_with("multipart/form-data") {
        let Ok(mut multipart) = Multipart::from_request(req, &state).await else {
            return api_err(StatusCode::BAD_REQUEST, AppError::validation("files"));
        };
        while let Ok(Some(field)) = multipart.next_field().await {
            let file_name = field
                .file_name()
                .map(str::to_owned)
                .unwrap_or_else(|| "image.png".to_owned());
            let Ok(data) = field.bytes().await else {
                return api_err(StatusCode::BAD_REQUEST, AppError::validation("files"));
            };
            files.push((file_name, data.to_vec()));
        }
    } else {
        let file_name = headers
            .get("x-mailx-file-name")
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| percent_encoding::percent_decode_str(raw).decode_utf8().ok())
            .map(|s| s.into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "image.png".to_owned());
        let Ok(bytes) = axum::body::to_bytes(req.into_body(), MAX_UPLOAD_BODY_BYTES).await else {
            return api_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                AppError::new(ErrorCode::AttachmentTooLarge),
            );
        };
        files.push((file_name, bytes.to_vec()));
    }
    if files.is_empty() {
        return api_err(StatusCode::BAD_REQUEST, AppError::validation("files"));
    }
    let expected_revision = query.expected_revision;
    let res = runtime
        .run_blocking(move |core| {
            let draft = core.get_draft(&draft_id)?;
            let limit = core.attachment_policy(&draft.account_id)?.max_total_bytes;
            let total: u64 = files.iter().map(|(_, b)| b.len() as u64).sum();
            if total > limit {
                return Err(AppError::new(ErrorCode::AttachmentTooLarge));
            }
            let (updated, inserted) =
                core.add_inline_images(&draft_id, expected_revision, files)?;
            Ok(json!({ "draft": updated, "inserted": inserted }))
        })
        .await;
    match res {
        Ok(data) => api_ok(data),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

use axum::extract::FromRequest as _;

async fn drafts_inline_image_preview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((draft_id, attachment_id)): AxumPath<(String, String)>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime
        .run_blocking(move |core| core.inline_image_preview(&draft_id, &attachment_id))
        .await
    {
        Ok((mime, bytes)) => binary_response(StatusCode::OK, &mime, bytes, None),
        Err(err) => api_err(StatusCode::NOT_FOUND, err),
    }
}

async fn emails_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<EmailListQuery>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime
        .run_blocking(move |core| core.list_emails(&query))
        .await
    {
        Ok(page) => api_ok(page),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn emails_query(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(query): Json<EmailListQuery>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime
        .run_blocking(move |core| core.list_emails(&query))
        .await
    {
        Ok(page) => api_ok(page),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn emails_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(email_id): AxumPath<String>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime
        .run_blocking(move |core| core.get_email(&email_id))
        .await
    {
        Ok(detail) => api_ok(detail),
        Err(err) => api_err(
            if err.code == ErrorCode::NotFound {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            },
            err,
        ),
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PrepareBodyBody {
    #[serde(default)]
    load_remote_images: bool,
    #[serde(default)]
    translation: Option<String>,
    #[serde(default)]
    expected_revision: Option<u32>,
}

async fn emails_prepare_body(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(email_id): AxumPath<String>,
    body_bytes: Bytes,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let args: PrepareBodyBody = if body_bytes.is_empty() {
        PrepareBodyBody::default()
    } else {
        match serde_json::from_slice(&body_bytes) {
            Ok(a) => a,
            Err(_) => return api_err(StatusCode::BAD_REQUEST, AppError::validation("request")),
        }
    };

    if let Some(rev) = args.expected_revision {
        return match runtime
            .body_store
            .prepare_draft(&runtime.core, email_id, rev)
            .await
        {
            Ok(prepared) => api_ok(prepared),
            Err(err) => api_err(StatusCode::NOT_FOUND, err),
        };
    }

    let settings = match runtime.run_settings(|s| s.get()).await {
        Ok(s) => s.settings,
        Err(err) => return api_err(StatusCode::BAD_REQUEST, err),
    };
    let policy = settings.security.remote_images;
    let allow = match policy {
        mailx_core::RemoteImagePolicy::Automatic => true,
        mailx_core::RemoteImagePolicy::Ask => args.load_remote_images,
        mailx_core::RemoteImagePolicy::Never => false,
    };
    let explicit = policy == mailx_core::RemoteImagePolicy::Ask && args.load_remote_images;
    let translation = args
        .translation
        .map(|target| (target, settings.translation.include_quotes));

    match runtime
        .body_store
        .prepare_email(
            &runtime.core,
            email_id.clone(),
            allow,
            explicit,
            translation,
        )
        .await
    {
        Ok(prepared) => api_ok(prepared),
        Err(err) if err.code == ErrorCode::NotFound => {
            // Also allow preparing an owned draft by draft ID when no expectedRevision was passed.
            let draft_lookup = runtime
                .run_blocking({
                    let id_clone = email_id.clone();
                    move |core| core.get_draft(&id_clone)
                })
                .await;
            if let Ok(draft) = draft_lookup
                && let Ok(prepared) = runtime
                    .body_store
                    .prepare_draft(&runtime.core, email_id, draft.revision)
                    .await
            {
                return api_ok(prepared);
            }
            api_err(StatusCode::NOT_FOUND, err)
        }
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseBodyBody {
    document_token: String,
}

async fn emails_release_body(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(email_id): AxumPath<String>,
    Json(req): Json<ReleaseBodyBody>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime.body_store.release(&email_id, &req.document_token) {
        Ok(()) => api_ok(Value::Null),
        Err(err) => api_err(StatusCode::NOT_FOUND, err),
    }
}

async fn emails_download_attachment(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((email_id, attachment_id)): AxumPath<(String, String)>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime
        .core
        .attachment_content(email_id, attachment_id)
        .await
    {
        Ok(file) => binary_response(
            StatusCode::OK,
            "application/octet-stream",
            file.bytes,
            Some(&file.info.file_name),
        ),
        Err(err) => api_err(StatusCode::NOT_FOUND, err),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveDownloadBody {
    attachment_ids: Vec<String>,
}

async fn emails_download_attachment_archive(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(email_id): AxumPath<String>,
    Json(req): Json<ArchiveDownloadBody>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime
        .core
        .attachment_archive(email_id, req.attachment_ids)
        .await
    {
        Ok(bytes) => binary_response(
            StatusCode::OK,
            "application/zip",
            bytes,
            Some("attachments.zip"),
        ),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActionIcsBody {
    input: ActionItemExportInput,
}

async fn action_items_download_ics(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ActionIcsBody>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let ics = match mailx_core::MailxCore::generate_action_item_ics(&req.input) {
        Ok(text) => text,
        Err(err) => return api_err(StatusCode::BAD_REQUEST, err),
    };
    let filename = match req.input.kind {
        ActionItemKind::Event => "event.ics",
        ActionItemKind::Task => "task.ics",
    };
    let _ = runtime
        .core
        .set_action_item_status(
            req.input.email_id,
            req.input.item_id,
            ActionItemStatus::Added,
        )
        .await;
    binary_response(
        StatusCode::OK,
        "text/calendar; charset=utf-8",
        ics.into_bytes(),
        Some(filename),
    )
}

async fn signatures_upload_images(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    req: axum::extract::Request,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    if content_type.starts_with("multipart/form-data") {
        let Ok(mut multipart) = Multipart::from_request(req, &state).await else {
            return api_err(StatusCode::BAD_REQUEST, AppError::validation("files"));
        };
        let mut files = Vec::new();
        while let Ok(Some(field)) = multipart.next_field().await {
            let name = field
                .file_name()
                .map(str::to_owned)
                .unwrap_or_else(|| "image.png".to_owned());
            let Ok(bytes) = field.bytes().await else {
                return api_err(StatusCode::BAD_REQUEST, AppError::validation("files"));
            };
            if bytes.len() as u64 > MAX_SIGNATURE_IMAGE_BYTES {
                return api_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    AppError::new(ErrorCode::AttachmentTooLarge),
                );
            }
            files.push((name, bytes.to_vec()));
        }
        let rt_clone = Arc::clone(&runtime);
        let res = runtime
            .run_blocking(move |core| {
                let mut out = Vec::with_capacity(files.len());
                for (name, bytes) in files {
                    let (meta, _mime, preview) = core.prepare_signature_image(&name, &bytes)?;
                    rt_clone.staged_images.put(meta.id.clone(), preview);
                    out.push(meta);
                }
                Ok(out)
            })
            .await;
        return match res {
            Ok(staged) => api_ok(staged),
            Err(err) => api_err(StatusCode::BAD_REQUEST, err),
        };
    }

    let file_name = headers
        .get("x-mailx-file-name")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| percent_encoding::percent_decode_str(raw).decode_utf8().ok())
        .map(|s| s.into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "image.png".to_owned());
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), MAX_UPLOAD_BODY_BYTES).await else {
        return api_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            AppError::new(ErrorCode::AttachmentTooLarge),
        );
    };
    if bytes.len() as u64 > MAX_SIGNATURE_IMAGE_BYTES {
        return api_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            AppError::new(ErrorCode::AttachmentTooLarge),
        );
    }
    let rt_clone = Arc::clone(&runtime);
    let data_vec = bytes.to_vec();
    match runtime
        .run_blocking(move |core| {
            let (meta, _mime, preview) = core.prepare_signature_image(&file_name, &data_vec)?;
            rt_clone.staged_images.put(meta.id.clone(), preview);
            Ok(meta)
        })
        .await
    {
        Ok(meta) => api_ok(meta),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SignaturePreviewQuery {
    #[serde(default)]
    signature_id: Option<String>,
    #[serde(default)]
    template_id: Option<String>,
}

async fn signatures_image_preview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(image_id): AxumPath<String>,
    Query(query): Query<SignaturePreviewQuery>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    if let Some(bytes) = runtime.staged_images.get(&image_id) {
        return binary_response(StatusCode::OK, "application/octet-stream", bytes, None);
    }
    let Some(sig_id) = query.signature_id else {
        return api_err(StatusCode::NOT_FOUND, AppError::new(ErrorCode::NotFound));
    };
    match runtime
        .run_blocking(move |core| core.signature_image_preview(&sig_id, &image_id))
        .await
    {
        Ok((mime, bytes)) => binary_response(StatusCode::OK, &mime, bytes, None),
        Err(err) => api_err(StatusCode::NOT_FOUND, err),
    }
}

async fn templates_upload_attachments(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let mut files = Vec::new();
    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field
            .file_name()
            .map(str::to_owned)
            .unwrap_or_else(|| "attachment.bin".to_owned());
        let Ok(bytes) = field.bytes().await else {
            return api_err(StatusCode::BAD_REQUEST, AppError::validation("files"));
        };
        if bytes.len() as u64 > MAX_TEMPLATE_ATTACHMENT_BYTES {
            return api_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                AppError::new(ErrorCode::AttachmentTooLarge),
            );
        }
        files.push((name, bytes.to_vec()));
    }
    if files.is_empty() {
        return api_err(StatusCode::BAD_REQUEST, AppError::validation("files"));
    }
    match runtime
        .run_blocking(move |core| {
            files
                .into_iter()
                .map(|(name, bytes)| core.prepare_template_attachment(&name, &bytes))
                .collect::<Result<Vec<_>, AppError>>()
        })
        .await
    {
        Ok(staged) => api_ok(staged),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn templates_image_preview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(image_id): AxumPath<String>,
    Query(query): Query<SignaturePreviewQuery>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    if let Some(bytes) = runtime.staged_images.get(&image_id) {
        return binary_response(StatusCode::OK, "application/octet-stream", bytes, None);
    }
    let Some(tpl_id) = query.template_id else {
        return api_err(StatusCode::NOT_FOUND, AppError::new(ErrorCode::NotFound));
    };
    match runtime
        .run_blocking(move |core| core.template_image_preview(&tpl_id, &image_id))
        .await
    {
        Ok((mime, bytes)) => binary_response(StatusCode::OK, &mime, bytes, None),
        Err(err) => api_err(StatusCode::NOT_FOUND, err),
    }
}

async fn rpc_dispatch(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(command): AxumPath<String>,
    body_bytes: Bytes,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let payload: Value = if body_bytes.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(&body_bytes) {
            Ok(v) => v,
            Err(_) => return api_err(StatusCode::BAD_REQUEST, AppError::validation("request")),
        }
    };
    match rpc::dispatch(&state, &runtime, &command, payload).await {
        Ok(data) => api_ok(data),
        Err(err) => api_err(StatusCode::OK, err),
    }
}

fn binary_response(
    status: StatusCode,
    mime: &str,
    bytes: Vec<u8>,
    attachment_filename: Option<&str>,
) -> Response {
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "private, no-store");
    if let Some(filename) = attachment_filename {
        let safe_ascii: String = filename
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let encoded =
            percent_encoding::utf8_percent_encode(filename, percent_encoding::NON_ALPHANUMERIC);
        builder = builder.header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{safe_ascii}\"; filename*=UTF-8''{encoded}"),
        );
    }
    builder
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

const MAX_LOCAL_IMPORT_FILES: usize = 100;

struct TempDirGuard(std::path::PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn safe_import_extension(file_name: Option<&str>) -> &'static str {
    let ext = file_name
        .and_then(|name| std::path::Path::new(name).extension())
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some("mbox") => "mbox",
        Some("mboxrd") => "mboxrd",
        Some("mbx") => "mbx",
        _ => "eml",
    }
}

fn local_export_response(
    result: Result<(String, Vec<u8>), AppError>,
    mime: &str,
    fallback_name: &str,
) -> Response {
    match result {
        Ok((filename, bytes)) => {
            let name = if filename.trim().is_empty() {
                fallback_name.to_owned()
            } else {
                filename
            };
            binary_response(StatusCode::OK, mime, bytes, Some(&name))
        }
        Err(err) => api_err(
            if err.code == ErrorCode::NotFound {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            },
            err,
        ),
    }
}

async fn emails_export_local(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(email_id): AxumPath<String>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let result = runtime
        .run_blocking(move |core| core.export_local_message(&email_id))
        .await;
    local_export_response(result, "message/rfc822", "mail.eml")
}

async fn folders_export_local(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(folder_id): AxumPath<String>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let result = runtime
        .run_blocking(move |core| core.export_local_folder(&folder_id))
        .await;
    local_export_response(result, "application/mbox", "folder.mbox")
}

async fn folders_import_local(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(folder_id): AxumPath<String>,
    mut multipart: Multipart,
) -> Response {
    use tokio::io::AsyncWriteExt as _;

    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let import_dir = runtime
        .user_dir
        .join(format!(".local-import-{}", Uuid::new_v4()));
    if tokio::fs::create_dir(&import_dir).await.is_err() {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            AppError::new(ErrorCode::StorageUnavailable),
        );
    }
    let guard = TempDirGuard(import_dir.clone());
    let mut paths = Vec::new();
    let mut total_bytes: usize = 0;
    loop {
        let mut field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(_) => return api_err(StatusCode::BAD_REQUEST, AppError::validation("files")),
        };
        if paths.len() >= MAX_LOCAL_IMPORT_FILES {
            return api_err(StatusCode::BAD_REQUEST, AppError::validation("files"));
        }
        let ext = safe_import_extension(field.file_name());
        let file_path = import_dir.join(format!("import-{}.{ext}", paths.len()));
        let Ok(mut out) = tokio::fs::File::create(&file_path).await else {
            return api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                AppError::new(ErrorCode::StorageUnavailable),
            );
        };
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => {
                    total_bytes = total_bytes.saturating_add(chunk.len());
                    if total_bytes > MAX_UPLOAD_BODY_BYTES {
                        drop(out);
                        return api_err(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            AppError::new(ErrorCode::AttachmentTooLarge),
                        );
                    }
                    if out.write_all(&chunk).await.is_err() {
                        return api_err(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            AppError::new(ErrorCode::StorageUnavailable),
                        );
                    }
                }
                Ok(None) => break,
                Err(_) => return api_err(StatusCode::BAD_REQUEST, AppError::validation("files")),
            }
        }
        if out.flush().await.is_err() {
            return api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                AppError::new(ErrorCode::StorageUnavailable),
            );
        }
        paths.push(file_path);
    }
    if paths.is_empty() {
        return api_err(StatusCode::BAD_REQUEST, AppError::validation("files"));
    }
    let res = runtime
        .run_blocking(move |core| {
            let _guard = guard;
            core.import_local_messages(&folder_id, &paths)
        })
        .await;
    match res {
        Ok(report) => api_ok(report),
        Err(err) => api_err(
            if err.code == ErrorCode::NotFound {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            },
            err,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::CreatedSession;
    use crate::config::ServerConfig;
    use axum::http::Request;
    use tempfile::TempDir;
    use tower::ServiceExt;

    const TEST_ORIGIN: &str = "https://mail.example.test";

    fn test_state(data_dir: &std::path::Path) -> Arc<AppState> {
        let dir = data_dir.to_string_lossy().into_owned();
        let cfg = ServerConfig::from_lookup(move |k| match k {
            "MAILX_DATA_DIR" => Some(dir.clone()),
            "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
            "MAILX_PUBLIC_ORIGIN" => Some(TEST_ORIGIN.to_owned()),
            "MAILX_AUTH_MODE" => Some("oidc".to_owned()),
            "MAILX_OIDC_ISSUER" => Some("https://idp.example.test".to_owned()),
            "MAILX_OIDC_CLIENT_ID" => Some("mailx-web".to_owned()),
            _ => None,
        })
        .unwrap();
        AppState::new(cfg).unwrap()
    }

    fn session_for(state: &Arc<AppState>, sub: &str, email: &str) -> CreatedSession {
        state
            .auth
            .login_or_provision_oidc(sub, email, email, "user", None)
            .unwrap()
    }

    fn authed_json_req(
        method: Method,
        uri: &str,
        session: Option<&CreatedSession>,
        payload: Option<Value>,
    ) -> Request<Body> {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::ORIGIN, TEST_ORIGIN);
        if let Some(s) = session {
            builder = builder
                .header(
                    header::COOKIE,
                    format!("{SESSION_COOKIE_NAME}={}", s.cookie_value),
                )
                .header("x-csrf-token", &s.csrf_token);
        }
        let body = if let Some(val) = payload {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(&val).unwrap())
        } else {
            Body::empty()
        };
        builder.body(body).unwrap()
    }

    fn multipart_import_req(
        uri: &str,
        session: Option<&CreatedSession>,
        filename: &str,
        content: &[u8],
    ) -> Request<Body> {
        let boundary = "----mailx-test-boundary";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(content);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::ORIGIN, TEST_ORIGIN)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            );
        if let Some(s) = session {
            builder = builder
                .header(
                    header::COOKIE,
                    format!("{SESSION_COOKIE_NAME}={}", s.cookie_value),
                )
                .header("x-csrf-token", &s.csrf_token);
        }
        builder.body(Body::from(body)).unwrap()
    }

    async fn body_bytes(resp: Response) -> Vec<u8> {
        axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec()
    }

    async fn body_json(resp: Response) -> Value {
        serde_json::from_slice(&body_bytes(resp).await).unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn local_folders_import_export_and_user_isolation_round_trip() {
        let dir = TempDir::new().unwrap();
        let state = test_state(dir.path());
        let user_a = session_for(&state, "sub-a", "a@example.test");
        let user_b = session_for(&state, "sub-b", "b@example.test");
        let app = router(Arc::clone(&state));

        // Unauthenticated export/import must fail closed.
        let unauth_import = app
            .clone()
            .oneshot(multipart_import_req(
                "/api/v1/folders/f1/import",
                None,
                "sample.eml",
                b"Subject: Nope\r\n\r\nhi",
            ))
            .await
            .unwrap();
        assert_eq!(unauth_import.status(), StatusCode::UNAUTHORIZED);

        let unauth_export = app
            .clone()
            .oneshot(authed_json_req(
                Method::GET,
                "/api/v1/folders/f1/export",
                None,
                None,
            ))
            .await
            .unwrap();
        assert_eq!(unauth_export.status(), StatusCode::UNAUTHORIZED);

        // Create and rename local folder via RPC.
        let created = body_json(
            app.clone()
                .oneshot(authed_json_req(
                    Method::POST,
                    "/api/v1/rpc/folders_create_local",
                    Some(&user_a),
                    Some(json!({ "name": "Local Archive" })),
                ))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(created["ok"], true, "{created}");
        let folder_id = created["data"]["id"].as_str().unwrap().to_owned();

        let renamed = body_json(
            app.clone()
                .oneshot(authed_json_req(
                    Method::POST,
                    "/api/v1/rpc/folders_rename_local",
                    Some(&user_a),
                    Some(json!({ "folderId": folder_id, "name": "Receipts" })),
                ))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(renamed["ok"], true, "{renamed}");
        assert_eq!(renamed["data"]["name"], "Receipts");

        // Import an `.eml` with an adversarial path-like filename safely.
        let eml = b"From: sender@example.test\r\nSubject: Web Local Import\r\nMessage-ID: <web-import-1@example.test>\r\n\r\nHello web local archive!";
        let import_resp = app
            .clone()
            .oneshot(multipart_import_req(
                &format!("/api/v1/folders/{folder_id}/import"),
                Some(&user_a),
                "../../evil/sample.eml",
                eml,
            ))
            .await
            .unwrap();
        assert_eq!(import_resp.status(), StatusCode::OK);
        let import_json = body_json(import_resp).await;
        assert_eq!(import_json["ok"], true, "{import_json}");
        assert_eq!(import_json["data"]["imported"], 1);
        let batch_id = import_json["data"]["batchId"].as_str().unwrap().to_owned();
        for user_entry in std::fs::read_dir(dir.path().join("users")).unwrap() {
            let user_entry = user_entry.unwrap();
            for item in std::fs::read_dir(user_entry.path()).unwrap() {
                let name = item.unwrap().file_name();
                assert!(
                    !name.to_string_lossy().starts_with(".local-import-"),
                    "leftover import temp dir: {name:?}"
                );
            }
        }

        let listed = body_json(
            app.clone()
                .oneshot(authed_json_req(
                    Method::POST,
                    "/api/v1/rpc/emails_list",
                    Some(&user_a),
                    Some(json!({ "query": { "folderId": folder_id } })),
                ))
                .await
                .unwrap(),
        )
        .await;
        let email_id = listed["data"]["items"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        // Export message as `.eml` and folder as `.mbox`.
        let exported_msg = app
            .clone()
            .oneshot(authed_json_req(
                Method::GET,
                &format!("/api/v1/emails/{email_id}/export"),
                Some(&user_a),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(exported_msg.status(), StatusCode::OK);
        assert_eq!(
            exported_msg
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("message/rfc822")
        );
        let msg_disposition = exported_msg
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .unwrap();
        assert!(msg_disposition.contains(".eml\""), "{msg_disposition}");
        assert_eq!(body_bytes(exported_msg).await, eml);

        let exported_folder = app
            .clone()
            .oneshot(authed_json_req(
                Method::GET,
                &format!("/api/v1/folders/{folder_id}/export"),
                Some(&user_a),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(exported_folder.status(), StatusCode::OK);
        assert_eq!(
            exported_folder
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/mbox")
        );
        let folder_disposition = exported_folder
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .unwrap();
        assert!(
            folder_disposition.contains(".mbox\""),
            "{folder_disposition}"
        );
        let mbox_text = String::from_utf8(body_bytes(exported_folder).await).unwrap();
        assert!(
            mbox_text.contains("From sender@example.test "),
            "{mbox_text}"
        );
        assert!(
            mbox_text.contains("Hello web local archive!"),
            "{mbox_text}"
        );

        // Cross-tenant isolation: user B cannot export or delete user A's folder/email.
        let b_export_folder = app
            .clone()
            .oneshot(authed_json_req(
                Method::GET,
                &format!("/api/v1/folders/{folder_id}/export"),
                Some(&user_b),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(b_export_folder.status(), StatusCode::NOT_FOUND);

        let b_export_email = app
            .clone()
            .oneshot(authed_json_req(
                Method::GET,
                &format!("/api/v1/emails/{email_id}/export"),
                Some(&user_b),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(b_export_email.status(), StatusCode::BAD_REQUEST);
        let b_export_email_json = body_json(b_export_email).await;
        assert_eq!(
            b_export_email_json["error"]["code"], "bodyNotCached",
            "{b_export_email_json}"
        );

        let b_delete_folder = body_json(
            app.clone()
                .oneshot(authed_json_req(
                    Method::POST,
                    "/api/v1/rpc/folders_delete_local",
                    Some(&user_b),
                    Some(json!({ "folderId": folder_id })),
                ))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(b_delete_folder["ok"], false, "{b_delete_folder}");

        // Undo import and delete local folder cleanly as user A.
        let undone = body_json(
            app.clone()
                .oneshot(authed_json_req(
                    Method::POST,
                    "/api/v1/rpc/local_import_undo",
                    Some(&user_a),
                    Some(json!({ "batchId": batch_id })),
                ))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(undone["ok"], true, "{undone}");
        assert_eq!(undone["data"], 1);

        let deleted = body_json(
            app.oneshot(authed_json_req(
                Method::POST,
                "/api/v1/rpc/folders_delete_local",
                Some(&user_a),
                Some(json!({ "folderId": folder_id })),
            ))
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(deleted["ok"], true, "{deleted}");
    }
}
