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
    MAX_IMPORT_FILES, MAX_SIGNATURE_IMAGE_BYTES, MAX_TEMPLATE_ATTACHMENT_BYTES, StartupStatus,
    UpdateDraftRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_stream::wrappers::{BroadcastStream, ReceiverStream};
use tower_http::services::{ServeDir, ServeFile};
use uuid::Uuid;

use crate::auth::{
    AuthError, AuthSessionResponse, CreateMcpTokenRequest, CreatedSession, LocalLoginRequest,
    LocalProof, LocalSetupCompleteRequest, LocalSetupRequest, LocalSetupResult,
    OIDC_TX_COOKIE_NAME, SESSION_COOKIE_NAME, ValidatedSession,
    build_clear_legacy_root_session_cookie, build_clear_oidc_tx_cookie, build_clear_session_cookie,
    build_oidc_tx_set_cookie, build_session_set_cookie, effective_cookie_secure, extract_cookie,
    random_url_token, recovery_codes_version, verify_csrf_and_origin_for_config,
};
use crate::mcp_http;
use crate::mcp_oauth_http;
use crate::state::{AppState, RequestError};
use crate::tenant_manager::{TenantError, UserRuntime};

const MAX_UPLOAD_BODY_BYTES: usize = 64 * 1024 * 1024;

pub fn router(state: Arc<AppState>) -> Router {
    let api_router = Router::new()
        .route("/api/v1/healthz", get(healthz))
        .route("/api/v1/readyz", get(readyz))
        // Auth & Session
        .route("/api/v1/auth/session", get(auth_session))
        .route("/api/v1/auth/logout", post(auth_logout))
        .route(
            "/api/v1/auth/sessions/revoke-others",
            post(auth_revoke_others),
        )
        .route("/api/v1/auth/oidc/login", get(auth_oidc_login))
        .route("/api/v1/auth/oidc/callback", get(auth_oidc_callback))
        .route(
            "/api/v1/auth/local/setup/prepare",
            post(auth_local_setup_prepare),
        )
        .route(
            "/api/v1/auth/local/setup/complete",
            post(auth_local_setup_complete),
        )
        .route("/api/v1/auth/local/setup", post(auth_local_setup))
        .route("/api/v1/auth/local/login", post(auth_local_login))
        .route("/api/v1/auth/totp/status", get(auth_totp_status))
        .route("/api/v1/auth/totp/enable/prepare", post(auth_totp_prepare))
        .route(
            "/api/v1/auth/totp/enable/complete",
            post(auth_totp_complete),
        )
        .route("/api/v1/auth/totp/disable", post(auth_totp_disable))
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
            "/api/v1/emails/{id}/openpgp/attachments/{index}/download",
            get(emails_download_decrypted_attachment),
        )
        .route(
            "/api/v1/emails/{id}/attachments/archive",
            post(emails_download_attachment_archive),
        )
        .route(
            "/api/v1/openpgp/keys/backup",
            post(openpgp_download_secret_key_backup),
        )
        // Encrypted `.mailxbak` backup export / preview / import for Web
        .route("/api/v1/e2ee/backup/export", post(e2ee_backup_export))
        .route("/api/v1/e2ee/backup/preview", post(e2ee_backup_preview))
        .route("/api/v1/e2ee/backup/import", post(e2ee_backup_import))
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

    let mut api_router = api_router
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BODY_BYTES))
        .with_state(Arc::clone(&state));
    if !state.config.separate_body_listener {
        api_router =
            api_router.merge(crate::body_server::body_routes().with_state(Arc::clone(&state)));
    }
    if state.config.web_branding.custom_static_dir.is_some() {
        let custom_router = Router::new()
            .route("/custom/{*path}", get(serve_custom_brand_asset))
            .with_state(Arc::clone(&state))
            .layer(axum::middleware::from_fn(apply_static_cache_control));
        api_router = api_router.merge(custom_router);
    }
    if let Some(static_dir) = &state.config.static_dir {
        let index_file = static_dir.join("index.html");
        let mut static_router = Router::new();
        if let Ok(manifest_raw) = std::fs::read_to_string(static_dir.join("site.webmanifest"))
            && let Some(rendered_manifest) =
                crate::web_branding::render_branded_manifest_json(&manifest_raw, &state.branding)
        {
            static_router = static_router.route_service(
                "/site.webmanifest",
                crate::web_branding::StaticDocService::manifest(rendered_manifest),
            );
        }
        if state.branding.has_head_overrides()
            && let Ok(base_html) = std::fs::read_to_string(&index_file)
        {
            let rendered =
                crate::web_branding::render_branded_index_html(&base_html, &state.branding);
            let index_svc = crate::web_branding::StaticDocService::html(rendered);
            static_router = static_router
                .route_service("/", index_svc.clone())
                .route_service("/index.html", index_svc.clone());
            if builtin {
                static_router = static_router.route_service("/oauth/authorize", index_svc.clone());
            }
            let spa_service = ServeDir::new(static_dir)
                .append_index_html_on_directories(false)
                .not_found_service(index_svc);
            static_router = static_router.fallback_service(spa_service);
        } else {
            let spa_service =
                ServeDir::new(static_dir).not_found_service(ServeFile::new(&index_file));
            if builtin {
                static_router =
                    static_router.route_service("/oauth/authorize", ServeFile::new(&index_file));
            }
            static_router = static_router.fallback_service(spa_service);
        }
        let static_router =
            static_router.layer(axum::middleware::from_fn(apply_static_cache_control));
        api_router.merge(static_router)
    } else {
        api_router
    }
}

const CACHE_NO_CACHE: &str = "no-cache";
const CACHE_IMMUTABLE_ASSET: &str = "public, max-age=31536000, immutable";
const CACHE_PUBLIC_STATIC: &str = "public, max-age=3600, stale-while-revalidate=86400";

fn is_html_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.trim_start()
                .get(..9)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("text/html"))
        })
}

fn is_html_entry_path(path: &str) -> bool {
    path == "/"
        || path == "/oauth/authorize"
        || path.ends_with('/')
        || path
            .rsplit('/')
            .next()
            .and_then(|seg| seg.rsplit_once('.'))
            .is_some_and(|(_, ext)| {
                ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm")
            })
}

fn has_version_query_param(query: &str) -> bool {
    url::form_urlencoded::parse(query.as_bytes()).any(|(k, v)| k == "v" && !v.is_empty())
}

async fn serve_custom_brand_asset(
    State(state): State<Arc<AppState>>,
    AxumPath(path): AxumPath<String>,
) -> Response {
    let key = format!("/custom/{}", path.trim_start_matches('/'));
    let Some(asset) = state.branding.assets.get(&key) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, asset.content_type)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            crate::web_branding::CUSTOM_ASSET_CSP,
        )
        .body(Body::from(asset.bytes.clone()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn apply_static_cache_control(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let is_read = matches!(*req.method(), Method::GET | Method::HEAD);
    let path = req.uri().path().to_owned();
    let versioned_custom =
        path.starts_with("/custom/") && req.uri().query().is_some_and(has_version_query_param);
    let mut resp = next.run(req).await;
    if !is_read || resp.headers().contains_key(header::CACHE_CONTROL) {
        return resp;
    }

    let policy = match resp.status() {
        StatusCode::OK | StatusCode::NOT_MODIFIED => {
            if is_html_entry_path(&path) || is_html_content_type(resp.headers()) {
                Some(CACHE_NO_CACHE)
            } else if path.starts_with("/assets/") || versioned_custom {
                Some(CACHE_IMMUTABLE_ASSET)
            } else {
                Some(CACHE_PUBLIC_STATIC)
            }
        }
        _ if is_html_content_type(resp.headers()) => Some(CACHE_NO_CACHE),
        _ => None,
    };

    if let Some(value) = policy {
        resp.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static(value),
        );
    }
    resp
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

/// Runs one command of the RPC table for a route that is not RPC-shaped.
///
/// Some operations are reachable both through `POST /api/v1/rpc/{command}` and
/// through a REST-shaped route (`GET /api/v1/drafts`, `PATCH /api/v1/settings`,
/// binary and streaming routes aside). The workflow behind a command — which
/// defaults it reads, which caches it revokes, which events it emits — must
/// exist once, so these routes only decode their inputs and hand the command to
/// the same dispatcher. What differs is the HTTP status mapping: REST routes
/// answer `404` for a missing record instead of the RPC convention of reporting
/// every business failure in the envelope.
async fn rpc_response(
    state: &Arc<AppState>,
    session_hash: &str,
    runtime: &Arc<UserRuntime>,
    command: &str,
    payload: Value,
) -> Response {
    match rpc::dispatch(state, runtime, session_hash, command, payload).await {
        Ok(data) => api_ok(data),
        Err(RequestError::Auth(err)) => auth_err_response(err),
        Err(RequestError::App(err)) => {
            let status = match err.code {
                ErrorCode::NotFound => StatusCode::NOT_FOUND,
                ErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
                _ => StatusCode::BAD_REQUEST,
            };
            api_err(status, err)
        }
    }
}

async fn authenticated_rpc(
    state: &Arc<AppState>,
    method: &Method,
    headers: &HeaderMap,
    command: &str,
    payload: Value,
) -> Response {
    let (session, runtime) = match require_authenticated_runtime(state, method, headers).await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };
    rpc_response(state, &session.session_hash, &runtime, command, payload).await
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
        AuthError::CsrfInvalid | AuthError::AccountDisabled | AuthError::InvalidPrepareToken => {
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
        .run_auth(move |auth| auth.validate_session(&raw_cookie))
        .await
        .map_err(auth_err_response)?
        .ok_or_else(|| auth_err_response(AuthError::Unauthenticated))?;

    verify_csrf_and_origin_for_config(method, headers, &state.config, Some(&session.csrf_token))
        .map_err(auth_err_response)?;

    let runtime = state
        .tenants
        .get_or_open(&session.user.id)
        .await
        .map_err(tenant_err_response)?;
    Ok((session, runtime))
}

pub(crate) async fn require_authenticated_session_only(
    state: &AppState,
    method: &Method,
    headers: &HeaderMap,
) -> Result<ValidatedSession, Box<Response>> {
    let Some(raw_cookie) = extract_cookie(headers, SESSION_COOKIE_NAME) else {
        return Err(Box::new(auth_err_response(AuthError::Unauthenticated)));
    };
    let session = state
        .run_auth(move |auth| auth.validate_session(&raw_cookie))
        .await
        .map_err(|e| Box::new(auth_err_response(e)))?
        .ok_or_else(|| Box::new(auth_err_response(AuthError::Unauthenticated)))?;

    verify_csrf_and_origin_for_config(method, headers, &state.config, Some(&session.csrf_token))
        .map_err(|e| Box::new(auth_err_response(e)))?;

    Ok(session)
}

async fn build_session_dto(
    state: &AppState,
    session: Option<&ValidatedSession>,
) -> Result<AuthSessionResponse, AuthError> {
    let local_enabled = state.config.auth_mode.allows_local();
    let oidc_enabled = state.oidc.is_some();
    // For a newly issued local session all authentication work has committed.
    // Return its cookie and any recovery codes even if tenant startup must wait
    // until the first workbench request.
    let setup_required =
        local_enabled && session.is_none() && state.run_auth(|auth| auth.setup_available()).await?;
    Ok(AuthSessionResponse {
        authenticated: session.is_some(),
        expires_at: session.map(|s| s.expires_at),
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
        branding: state.branding.dto.clone(),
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
    match state
        .run_auth(|auth| auth.ready_check().map_err(AuthError::Internal))
        .await
    {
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
        Some(cookie) => match state
            .run_auth(move |auth| auth.validate_session(&cookie))
            .await
        {
            Ok(s) => s,
            Err(e) => return auth_err_response(e),
        },
        None => None,
    };
    match build_session_dto(&state, validated.as_ref()).await {
        Ok(dto) => api_ok(dto),
        Err(e) => auth_err_response(e),
    }
}

async fn auth_logout(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    let tenants = Arc::clone(&state.tenants);
    if let Some(raw_cookie) = extract_cookie(&headers, SESSION_COOKIE_NAME)
        && let Err(err) = state
            .run_auth(move |auth| {
                auth.revoke_session_cookie(&raw_cookie)?;
                if let Some(runtime) = tenants.get_if_open(&session.user.id) {
                    runtime
                        .body_store
                        .revoke_sessions(|hash| hash == session.session_hash);
                }
                Ok(())
            })
            .await
    {
        return auth_err_response(err);
    }
    let secure = effective_cookie_secure(
        &headers,
        peer.map(|axum::extract::Extension(ConnectInfo(addr))| addr),
        &state.config,
    );
    let mut resp = api_ok(json!({ "loggedOut": true }));
    if let Ok(hv) = header::HeaderValue::from_str(&build_clear_session_cookie(secure)) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    if let Ok(hv) = header::HeaderValue::from_str(&build_clear_legacy_root_session_cookie(secure)) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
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
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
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
    let secure = effective_cookie_secure(
        &headers,
        peer.map(|axum::extract::Extension(ConnectInfo(addr))| addr),
        &state.config,
    );
    match oidc
        .begin_login_bound(&state, query.return_to.as_deref(), Some(&browser_token))
        .await
    {
        Ok(redirect_url) => {
            let mut resp = redirect_found(&redirect_url);
            let tx_cookie = build_oidc_tx_set_cookie(&browser_token, secure);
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
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Query(query): Query<OidcCallbackQuery>,
) -> Response {
    let Some(oidc) = state.oidc.as_ref() else {
        return redirect_found("/?auth_error=oidc_disabled");
    };

    let secure = effective_cookie_secure(
        &headers,
        peer.map(|axum::extract::Extension(ConnectInfo(addr))| addr),
        &state.config,
    );
    let browser_token = extract_cookie(&headers, OIDC_TX_COOKIE_NAME);

    // Consume state even on upstream error so pending transaction cannot be replayed,
    // but only clear the browser tx cookie when this request actually matched and
    // consumed the bound transaction.
    if let Some(err_code) = query.error.as_deref().filter(|s| !s.is_empty()) {
        let mut tx_consumed = false;
        if let Some(st) = query.state {
            tx_consumed = state
                .run_auth(move |auth| auth.consume_oidc_tx_bound(&st, browser_token.as_deref()))
                .await
                .ok()
                .flatten()
                .is_some();
        }
        let encoded_query = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("auth_error", err_code);
            form.finish()
        };
        let _ = &query.error_description;
        let resp = redirect_found(&format!("/?{encoded_query}"));
        return if tx_consumed {
            attach_clear_oidc_tx_cookie(resp, secure)
        } else {
            resp
        };
    }

    let raw_code = query.code.as_deref().unwrap_or("");
    let raw_state = query.state.as_deref().unwrap_or("");
    let verified = match oidc
        .complete_callback_bound(&state, raw_code, raw_state, browser_token.as_deref())
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let resp = redirect_found("/?auth_error=oidc_verification_failed");
            return if err.tx_consumed {
                attach_clear_oidc_tx_cookie(resp, secure)
            } else {
                resp
            };
        }
    };

    let return_to = verified.return_to;
    let prev_cookie = extract_cookie(&headers, SESSION_COOKIE_NAME);
    let created = match state
        .run_login(prev_cookie, move |auth, previous| {
            auth.login_or_provision_oidc(
                &verified.subject,
                &verified.email,
                &verified.display_name,
                &verified.role,
                previous,
            )
        })
        .await
    {
        Ok(s) => s,
        Err(AuthError::AccountDisabled) => {
            return attach_clear_oidc_tx_cookie(
                redirect_found("/?auth_error=account_disabled"),
                secure,
            );
        }
        Err(_) => {
            return attach_clear_oidc_tx_cookie(
                redirect_found("/?auth_error=oidc_login_failed"),
                secure,
            );
        }
    };

    // Eagerly initialize the user's isolated runtime directory (`mailx.sqlite3`, etc.) on login.
    if state.tenants.get_or_open(&created.user.id).await.is_err() {
        return attach_clear_oidc_tx_cookie(redirect_found("/?auth_error=server_busy"), secure);
    }

    let resp = attach_clear_oidc_tx_cookie(redirect_found(&return_to), secure);
    attach_session_cookie(resp, &created, secure)
}

fn attach_session_cookie(mut resp: Response, created: &CreatedSession, secure: bool) -> Response {
    let remaining = created
        .expires_at
        .saturating_sub(chrono::Utc::now().timestamp());
    let cookie = build_session_set_cookie(&created.cookie_value, secure, remaining);
    for value in [cookie, build_clear_legacy_root_session_cookie(secure)] {
        if let Ok(header) = header::HeaderValue::from_str(&value) {
            resp.headers_mut().append(header::SET_COOKIE, header);
        }
    }
    resp
}

async fn auth_local_setup_prepare(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<LocalSetupRequest>,
) -> Response {
    if !state.config.auth_mode.allows_local() {
        return auth_err_response(AuthError::SetupUnavailable);
    }
    if let Err(e) = verify_csrf_and_origin_for_config(&Method::POST, &headers, &state.config, None)
    {
        return auth_err_response(e);
    }
    if !req.enable_totp {
        return auth_err_response(AuthError::Validation(
            "Use local setup for password-only accounts.".into(),
        ));
    }
    let issuer_label = state
        .branding
        .brand_name
        .clone()
        .unwrap_or_else(|| "MailX".to_owned());
    match state
        .run_auth(move |auth| {
            auth.prepare_local_admin_setup(
                &req.email,
                &req.display_name,
                &req.password,
                &issuer_label,
            )
        })
        .await
    {
        Ok(prepared) => api_ok(prepared),
        Err(e) => auth_err_response(e),
    }
}

async fn auth_local_setup_complete(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(req): Json<LocalSetupCompleteRequest>,
) -> Response {
    if !state.config.auth_mode.allows_local() {
        return auth_err_response(AuthError::SetupUnavailable);
    }
    if let Err(e) = verify_csrf_and_origin_for_config(&Method::POST, &headers, &state.config, None)
    {
        return auth_err_response(e);
    }
    let (created, totp_secret, otpauth_uri, recovery_codes) = match state
        .run_auth(move |auth| auth.complete_local_admin_setup(&req.prepare_token, &req.totp_code))
        .await
    {
        Ok(res) => res,
        Err(e) => return auth_err_response(e),
    };

    let validated = created.validated();
    let session_dto = match build_session_dto(&state, Some(&validated)).await {
        Ok(d) => d,
        Err(e) => return auth_err_response(e),
    };

    let resp = api_ok(LocalSetupResult {
        session: session_dto,
        totp_secret: Some(totp_secret),
        otpauth_uri: Some(otpauth_uri),
        recovery_codes_version: recovery_codes_version(&recovery_codes),
        recovery_codes,
    });
    let secure = effective_cookie_secure(
        &headers,
        peer.map(|axum::extract::Extension(ConnectInfo(addr))| addr),
        &state.config,
    );
    attach_session_cookie(resp, &created, secure)
}

async fn auth_local_setup(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(req): Json<LocalSetupRequest>,
) -> Response {
    if !state.config.auth_mode.allows_local() {
        return auth_err_response(AuthError::SetupUnavailable);
    }
    if let Err(e) = verify_csrf_and_origin_for_config(&Method::POST, &headers, &state.config, None)
    {
        return auth_err_response(e);
    }
    let issuer_label = state
        .branding
        .brand_name
        .clone()
        .unwrap_or_else(|| "MailX".to_owned());
    let (created, totp_secret, otpauth_uri, recovery_codes) = match state
        .run_auth(move |auth| {
            if !req.enable_totp {
                let created = auth.setup_password_only(&req)?;
                return Ok((created, None, None, Vec::new()));
            }
            auth.setup_local_admin(&req.email, &req.display_name, &req.password, &issuer_label)
                .map(|(session, secret, uri, codes)| (session, Some(secret), Some(uri), codes))
        })
        .await
    {
        Ok(res) => res,
        Err(e) => return auth_err_response(e),
    };

    let validated = created.validated();
    let session_dto = match build_session_dto(&state, Some(&validated)).await {
        Ok(d) => d,
        Err(e) => return auth_err_response(e),
    };

    let resp = api_ok(LocalSetupResult {
        session: session_dto,
        totp_secret,
        otpauth_uri,
        recovery_codes_version: recovery_codes_version(&recovery_codes),
        recovery_codes,
    });
    let secure = effective_cookie_secure(
        &headers,
        peer.map(|axum::extract::Extension(ConnectInfo(addr))| addr),
        &state.config,
    );
    attach_session_cookie(resp, &created, secure)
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
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(req): Json<LocalLoginRequest>,
) -> Response {
    if !state.config.auth_mode.allows_local() {
        return auth_err_response(AuthError::InvalidCredentials);
    }
    if let Err(e) = verify_csrf_and_origin_for_config(&Method::POST, &headers, &state.config, None)
    {
        return auth_err_response(e);
    }
    let peer_addr = peer.map(|axum::extract::Extension(ConnectInfo(addr))| addr);
    let client_ip = extract_client_ip(&headers, peer_addr, &state.config);
    let prev_cookie = extract_cookie(&headers, SESSION_COOKIE_NAME);

    let created = match state
        .run_login(prev_cookie, move |auth, previous| {
            auth.login_local_with_lifetime(
                &req.email,
                &req.password,
                req.totp_code.as_deref(),
                &client_ip,
                previous,
                req.remember_me,
            )
        })
        .await
    {
        Ok(s) => s,
        Err(e) => return auth_err_response(e),
    };

    let validated = created.validated();
    let session_dto = match build_session_dto(&state, Some(&validated)).await {
        Ok(d) => d,
        Err(e) => return auth_err_response(e),
    };

    let resp = api_ok(session_dto);
    let secure = effective_cookie_secure(&headers, peer_addr, &state.config);
    attach_session_cookie(resp, &created, secure)
}

async fn auth_totp_status(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::GET, &headers).await {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    match state.run_auth(move |auth| auth.totp_status(&session)).await {
        Ok((enabled, remaining, version)) => api_ok(json!({
            "recoveryCodesVersion": version,
            "totpEnabled": enabled,
            "remainingRecoveryCodes": remaining,
        })),
        Err(e) => auth_err_response(e),
    }
}

async fn local_security_session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<ValidatedSession, Box<Response>> {
    let session = require_authenticated_session_only(state, &Method::POST, headers).await?;
    if !state.config.auth_mode.allows_local() || !session.user.is_local() {
        return Err(Box::new(api_err(
            StatusCode::FORBIDDEN,
            AppError::new(ErrorCode::Unsupported),
        )));
    }
    Ok(session)
}

async fn auth_revoke_others(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(proof): Json<LocalProof>,
) -> Response {
    let session = match local_security_session(&state, &headers).await {
        Ok(session) => session,
        Err(resp) => return *resp,
    };
    let tenants = Arc::clone(&state.tenants);
    let client_ip = extract_client_ip(&headers, peer.map(|p| p.0.0), &state.config);
    match state
        .run_auth(move |auth| {
            let revoked = auth.revoke_other_sessions(&session, &proof, &client_ip)?;
            if !revoked.is_empty()
                && let Some(runtime) = tenants.get_if_open(&session.user.id)
            {
                runtime
                    .body_store
                    .revoke_sessions(|hash| revoked.contains(hash));
            }
            Ok(revoked.len())
        })
        .await
    {
        Ok(count) => api_ok(json!({"revokedCount": count})),
        Err(err) => auth_err_response(err),
    }
}

async fn auth_totp_prepare(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(proof): Json<LocalProof>,
) -> Response {
    let session = match local_security_session(&state, &headers).await {
        Ok(session) => session,
        Err(resp) => return *resp,
    };
    let client_ip = extract_client_ip(&headers, peer.map(|p| p.0.0), &state.config);
    let issuer = state
        .branding
        .brand_name
        .clone()
        .unwrap_or_else(|| "MailX".to_owned());
    match state
        .run_auth(move |auth| {
            auth.prepare_enrollment(&session, &proof.password, &client_ip, &issuer)
        })
        .await
    {
        Ok(prepared) => api_ok(prepared),
        Err(err) => auth_err_response(err),
    }
}

async fn auth_totp_complete(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(req): Json<LocalSetupCompleteRequest>,
) -> Response {
    let session = match local_security_session(&state, &headers).await {
        Ok(session) => session,
        Err(resp) => return *resp,
    };
    let secure = effective_cookie_secure(&headers, peer.map(|p| p.0.0), &state.config);
    match state
        .run_factor_change(session, move |auth, session| {
            auth.complete_enrollment(session, &req.prepare_token, &req.totp_code)
        })
        .await
    {
        Ok((created, codes)) => factor_changed(&state, created, Some(codes), secure).await,
        Err(err) => auth_err_response(err),
    }
}

async fn auth_totp_disable(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(proof): Json<LocalProof>,
) -> Response {
    let session = match local_security_session(&state, &headers).await {
        Ok(session) => session,
        Err(resp) => return *resp,
    };
    let peer_addr = peer.map(|p| p.0.0);
    let client_ip = extract_client_ip(&headers, peer_addr, &state.config);
    let secure = effective_cookie_secure(&headers, peer_addr, &state.config);
    match state
        .run_factor_change(session, move |auth, session| {
            auth.disable_totp(session, &proof, &client_ip)
        })
        .await
    {
        Ok(created) => factor_changed(&state, created, None, secure).await,
        Err(err) => auth_err_response(err),
    }
}

async fn factor_changed(
    state: &Arc<AppState>,
    created: CreatedSession,
    codes: Option<Vec<String>>,
    secure: bool,
) -> Response {
    let session = match build_session_dto(state, Some(&created.validated())).await {
        Ok(session) => session,
        Err(err) => return auth_err_response(err),
    };
    let mut data = json!({ "session": session });
    if let Some(codes) = codes {
        data["recoveryCodesVersion"] = json!(recovery_codes_version(&codes));
        data["recoveryCodes"] = json!(codes);
    }
    attach_session_cookie(api_ok(data), &created, secure)
}

async fn auth_totp_regenerate(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(proof): Json<LocalProof>,
) -> Response {
    let session = match local_security_session(&state, &headers).await {
        Ok(session) => session,
        Err(resp) => return *resp,
    };
    let client_ip = extract_client_ip(&headers, peer.map(|p| p.0.0), &state.config);
    match state
        .run_auth(move |auth| auth.regenerate_totp_recovery_codes(&session, &proof, &client_ip))
        .await
    {
        Ok(codes) => api_ok(json!({
            "recoveryCodesVersion": recovery_codes_version(&codes),
            "recoveryCodes": codes,
        })),
        Err(err) => auth_err_response(err),
    }
}

async fn auth_list_mcp_tokens(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::GET, &headers).await {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    let user_id = session.user.id;
    match state
        .run_auth(move |auth| auth.list_mcp_tokens(&user_id))
        .await
    {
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
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    let user_id = session.user.id;
    match state
        .run_auth(move |auth| auth.create_mcp_token(&user_id, &req.name, req.ttl_days))
        .await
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
    let session = match require_authenticated_session_only(&state, &Method::DELETE, &headers).await
    {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    let user_id = session.user.id;
    match state
        .run_auth(move |auth| auth.revoke_mcp_token(&user_id, &token_id))
        .await
    {
        Ok(revoked) => api_ok(json!({ "revoked": revoked })),
        Err(e) => auth_err_response(e),
    }
}

// ---------------------------------------------------------------------------
// SSE Real-Time Event Stream (`/api/v1/events`)
// ---------------------------------------------------------------------------

struct SessionEvents {
    state: Arc<AppState>,
    session: ValidatedSession,
    changes: tokio::sync::watch::Receiver<()>,
    initial: Option<Event>,
    events: BroadcastStream<crate::tenant_manager::SsePayload>,
    _guard: crate::tenant_manager::OwnedSseGuard,
    next_check: tokio::time::Instant,
}

impl SessionEvents {
    async fn next(mut self) -> Option<(Result<Event, Infallible>, Self)> {
        loop {
            let remaining_ms = self
                .session
                .expires_at
                .saturating_mul(1000)
                .saturating_sub(chrono::Utc::now().timestamp_millis());
            if remaining_ms <= 0 {
                return None;
            }
            let deadline = tokio::time::Instant::now()
                + Duration::from_millis(remaining_ms.min(30_000) as u64);
            // Pause delivery while checking a revocation, even when a mail event
            // is already queued. Periodic checks also catch out-of-process resets.
            if self.next_check > tokio::time::Instant::now() {
                tokio::select! {
                    biased;
                    changed = self.changes.changed() => changed.ok()?,
                    _ = tokio::time::sleep_until(self.next_check.min(deadline)) => {},
                    _ = std::future::ready(()), if self.initial.is_some() => {
                        return Some((Ok(self.initial.take()?), self));
                    }
                    item = self.events.next() => {
                        if chrono::Utc::now().timestamp() >= self.session.expires_at {
                            return None;
                        }
                        let event = match item? {
                            Ok(payload) => Event::default()
                                .id(payload.id.to_string())
                                .event("mailx-state")
                                .data(json!({"event": payload.event, "payload": payload.data}).to_string()),
                            Err(_) => Event::default().event("resync").data(r#"{"lagged":true}"#),
                        };
                        return Some((Ok(event), self));
                    }
                }
            }
            let hash = self.session.session_hash.clone();
            if !self
                .state
                .run_auth(move |auth| auth.session_is_active(&hash))
                .await
                .ok()?
            {
                return None;
            }
            self.next_check = tokio::time::Instant::now() + Duration::from_secs(30);
        }
    }
}

async fn sse_events(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let changes = state.subscribe_session_changes();
    let (session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(pair) => pair,
            Err(resp) => return resp,
        };

    let reconnected = headers.contains_key("last-event-id");
    let (rx, sse_guard) = runtime.subscribe_sse();

    let initial_data = json!({
        "reconnected": reconnected,
        "userId": runtime.user_id,
    });
    let source = SessionEvents {
        initial: Some(
            Event::default()
                .event("ready")
                .data(initial_data.to_string()),
        ),
        state,
        session,
        changes,
        events: BroadcastStream::new(rx),
        _guard: sse_guard,
        // Recheck after opening the tenant, before delivering the ready event.
        next_check: tokio::time::Instant::now(),
    };
    let events = futures_util::stream::unfold(source, SessionEvents::next);
    let mut resp = Sse::new(events)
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
    authenticated_rpc(&state, &Method::GET, &headers, "settings_get", json!({})).await
}

async fn settings_patch(
    State(state): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    Json(patch): Json<Value>,
) -> Response {
    authenticated_rpc(
        &state,
        &method,
        &headers,
        "settings_update",
        json!({ "request": patch }),
    )
    .await
}

async fn accounts_list(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    authenticated_rpc(&state, &Method::GET, &headers, "accounts_list", json!({})).await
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
    // Not routed through the command table: the request carries credential
    // material, so it is deliberately not serializable.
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
    authenticated_rpc(
        &state,
        &Method::GET,
        &headers,
        "drafts_list",
        json!({ "accountId": query.account_id }),
    )
    .await
}

async fn drafts_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateDraftRequest>,
) -> Response {
    authenticated_rpc(
        &state,
        &Method::POST,
        &headers,
        "drafts_create",
        json!({ "request": req }),
    )
    .await
}

async fn drafts_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    authenticated_rpc(
        &state,
        &Method::GET,
        &headers,
        "drafts_get",
        json!({ "id": id }),
    )
    .await
}

async fn drafts_patch(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(mut req): Json<UpdateDraftRequest>,
) -> Response {
    req.id = id;
    authenticated_rpc(
        &state,
        &Method::PATCH,
        &headers,
        "drafts_update",
        json!({ "request": req }),
    )
    .await
}

async fn drafts_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    authenticated_rpc(
        &state,
        &Method::DELETE,
        &headers,
        "drafts_delete",
        json!({ "id": id }),
    )
    .await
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
    authenticated_rpc(
        &state,
        &Method::GET,
        &headers,
        "emails_list",
        json!({ "query": query }),
    )
    .await
}

async fn emails_query(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(query): Json<EmailListQuery>,
) -> Response {
    authenticated_rpc(
        &state,
        &Method::POST,
        &headers,
        "emails_list",
        json!({ "query": query }),
    )
    .await
}

async fn emails_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(email_id): AxumPath<String>,
) -> Response {
    authenticated_rpc(
        &state,
        &Method::GET,
        &headers,
        "emails_get",
        json!({ "emailId": email_id }),
    )
    .await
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
    let (session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let body_session = crate::body_server::BodySession {
        state: &state,
        hash: &session.session_hash,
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
            .prepare_draft(body_session, &runtime.core, email_id, rev)
            .await
        {
            Ok(prepared) => api_ok(prepared),
            Err(RequestError::Auth(err)) => auth_err_response(err),
            Err(RequestError::App(err)) => api_err(StatusCode::NOT_FOUND, err),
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
            body_session,
            &runtime.core,
            email_id.clone(),
            allow,
            explicit,
            translation,
        )
        .await
    {
        Ok(prepared) => api_ok(prepared),
        Err(RequestError::Auth(err)) => auth_err_response(err),
        Err(RequestError::App(err)) if err.code == ErrorCode::NotFound => {
            // Also allow preparing an owned draft by draft ID when no expectedRevision was passed.
            let draft_lookup = runtime
                .run_blocking({
                    let id_clone = email_id.clone();
                    move |core| core.get_draft(&id_clone)
                })
                .await;
            let Ok(draft) = draft_lookup else {
                return api_err(StatusCode::NOT_FOUND, err);
            };
            match runtime
                .body_store
                .prepare_draft(body_session, &runtime.core, email_id, draft.revision)
                .await
            {
                Ok(prepared) => api_ok(prepared),
                Err(RequestError::Auth(err)) => auth_err_response(err),
                Err(RequestError::App(_)) => api_err(StatusCode::NOT_FOUND, err),
            }
        }
        Err(RequestError::App(err)) => api_err(StatusCode::BAD_REQUEST, err),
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
    // The file name goes into the headers, so the metadata is read first and
    // the payload streams straight from its source afterwards.
    let info = match runtime
        .core
        .attachment_info(email_id.clone(), attachment_id.clone())
        .await
    {
        Ok(info) => info,
        Err(err) => return api_err(StatusCode::NOT_FOUND, err),
    };
    struct HttpAttachmentSink {
        tx: tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    }

    impl mailx_core::AttachmentSink for HttpAttachmentSink {
        fn on_chunk<'a>(
            &'a mut self,
            chunk: &'a [u8],
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AppError>> + Send + 'a>>
        {
            let owned = Bytes::copy_from_slice(chunk);
            Box::pin(async move {
                self.tx
                    .send(Ok(owned))
                    .await
                    .map_err(|_| AppError::new(ErrorCode::Internal))
            })
        }
    }

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
    let core = runtime.core.clone();
    let done = tx.clone();
    tokio::spawn(async move {
        let mut sink = HttpAttachmentSink { tx };
        let streamed = core
            .attachment_content_streaming(email_id, attachment_id, &mut sink)
            .await;
        drop(sink);
        if let Err(err) = streamed {
            let _ = done.send(Err(std::io::Error::other(err.message))).await;
        }
    });
    binary_body_response(
        StatusCode::OK,
        "application/octet-stream",
        Body::from_stream(ReceiverStream::new(rx)),
        Some(&info.file_name),
    )
}

/// An attachment inside an OpenPGP-encrypted message, decrypted for this
/// download only (docs/architecture/openpgp.md).
async fn emails_download_decrypted_attachment(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((email_id, index)): AxumPath<(String, u32)>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime
        .core
        .openpgp_decrypted_attachment(email_id, index)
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

/// A backup of an OpenPGP secret key, protected with the passphrase in the
/// body (docs/architecture/openpgp.md). POST so the passphrase never appears
/// in a URL or log line.
async fn openpgp_download_secret_key_backup(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<mailx_core::openpgp::ExportOpenPgpSecretKeyRequest>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime
        .run_blocking(move |c| c.openpgp_export_secret_key(request))
        .await
    {
        Ok(file) => binary_response(
            StatusCode::OK,
            "application/octet-stream",
            file.bytes,
            Some(&file.info.file_name),
        ),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WebBackupPreviewMeta {
    #[serde(default)]
    passphrase: Option<mailx_core::secrets::SecretValue>,
    #[serde(default)]
    recovery_key: Option<mailx_core::secrets::SecretValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WebBackupImportMeta {
    #[serde(default)]
    passphrase: Option<mailx_core::secrets::SecretValue>,
    #[serde(default)]
    recovery_key: Option<mailx_core::secrets::SecretValue>,
    #[serde(default)]
    strategy: mailx_core::E2eeMergeStrategy,
}

async fn read_backup_multipart(mut multipart: Multipart) -> Result<(Vec<u8>, String), AppError> {
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut meta_json: Option<String> = None;
    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|_| AppError::validation("backup"))?
    {
        match field.name() {
            Some("file") => {
                let mut buf = Vec::new();
                while let Some(chunk) = field
                    .chunk()
                    .await
                    .map_err(|_| AppError::validation("backup"))?
                {
                    if (buf.len() as u64).saturating_add(chunk.len() as u64)
                        > mailx_core::MAX_BACKUP_FILE_BYTES
                    {
                        return Err(AppError::validation("backup"));
                    }
                    buf.extend_from_slice(&chunk);
                }
                file_bytes = Some(buf);
            }
            Some("request") => {
                let mut buf = Vec::new();
                while let Some(chunk) = field
                    .chunk()
                    .await
                    .map_err(|_| AppError::validation("request"))?
                {
                    if buf.len().saturating_add(chunk.len()) > 64 * 1024 {
                        return Err(AppError::validation("request"));
                    }
                    buf.extend_from_slice(&chunk);
                }
                let text = String::from_utf8(buf).map_err(|_| AppError::validation("request"))?;
                meta_json = Some(text);
            }
            _ => {}
        }
    }
    let bytes = file_bytes.ok_or_else(|| AppError::validation("backup"))?;
    let meta = meta_json.ok_or_else(|| AppError::validation("request"))?;
    Ok((bytes, meta))
}

async fn e2ee_backup_export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<mailx_core::E2eeBackupExportRequest>,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    match runtime
        .run_blocking(move |c| {
            c.e2ee_sync()
                .export_backup(&req.passphrase, req.include_secrets)
        })
        .await
    {
        Ok(bytes) => {
            let filename = format!(
                "mailx-backup-{}.mailxbak",
                chrono::Utc::now().format("%Y%m%d-%H%M%S")
            );
            binary_response(
                StatusCode::OK,
                "application/octet-stream",
                bytes,
                Some(&filename),
            )
        }
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn e2ee_backup_preview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let (bytes, meta_json) = match read_backup_multipart(multipart).await {
        Ok(pair) => pair,
        Err(err) => return api_err(StatusCode::BAD_REQUEST, err),
    };
    let meta: WebBackupPreviewMeta = match serde_json::from_str(&meta_json) {
        Ok(m) => m,
        Err(_) => return api_err(StatusCode::BAD_REQUEST, AppError::validation("request")),
    };
    match runtime
        .run_blocking(move |c| {
            c.e2ee_sync().preview_backup(
                &bytes,
                meta.passphrase.as_ref(),
                meta.recovery_key.as_ref(),
            )
        })
        .await
    {
        Ok(preview) => api_ok(preview),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
    }
}

async fn e2ee_backup_import(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Response {
    let (_session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let (bytes, meta_json) = match read_backup_multipart(multipart).await {
        Ok(pair) => pair,
        Err(err) => return api_err(StatusCode::BAD_REQUEST, err),
    };
    let meta: WebBackupImportMeta = match serde_json::from_str(&meta_json) {
        Ok(m) => m,
        Err(_) => return api_err(StatusCode::BAD_REQUEST, AppError::validation("request")),
    };
    match runtime
        .run_blocking(move |c| {
            c.e2ee_sync().import_backup(
                &bytes,
                meta.passphrase.as_ref(),
                meta.recovery_key.as_ref(),
                meta.strategy,
            )
        })
        .await
    {
        Ok(outcome) => api_ok(outcome),
        Err(err) => api_err(StatusCode::BAD_REQUEST, err),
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
    let (session, runtime) =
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
    match rpc::dispatch(&state, &runtime, &session.session_hash, &command, payload).await {
        Ok(data) => api_ok(data),
        Err(RequestError::Auth(err)) => auth_err_response(err),
        Err(RequestError::App(err)) => api_err(StatusCode::OK, err),
    }
}

fn binary_body_response(
    status: StatusCode,
    mime: &str,
    body: Body,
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
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn binary_response(
    status: StatusCode,
    mime: &str,
    bytes: Vec<u8>,
    attachment_filename: Option<&str>,
) -> Response {
    binary_body_response(status, mime, Body::from(bytes), attachment_filename)
}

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
    let plan = match runtime
        .run_blocking(move |core| core.prepare_folder_export(&folder_id))
        .await
    {
        Ok(plan) => plan,
        Err(err) => {
            return api_err(
                if err.code == ErrorCode::NotFound {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::BAD_REQUEST
                },
                err,
            );
        }
    };
    let name = if plan.filename().trim().is_empty() {
        "folder.mbox".to_owned()
    } else {
        plan.filename().to_owned()
    };
    if plan.is_empty() {
        return binary_body_response(
            StatusCode::OK,
            "application/mbox",
            Body::empty(),
            Some(&name),
        );
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let core = runtime.core.clone();
    tokio::task::spawn_blocking(move || {
        if let Err(err) = core.stream_folder_export(plan, |chunk| {
            tx.blocking_send(Ok(Bytes::from(chunk))).map_err(|_| ())
        }) {
            let _ = tx.blocking_send(Err(std::io::Error::other(err.message)));
        }
    });
    binary_body_response(
        StatusCode::OK,
        "application/mbox",
        Body::from_stream(ReceiverStream::new(rx)),
        Some(&name),
    )
}

fn multipart_import_error_response(err: axum::extract::multipart::MultipartError) -> Response {
    if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
        api_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            AppError::new(ErrorCode::AttachmentTooLarge),
        )
    } else {
        api_err(StatusCode::BAD_REQUEST, AppError::validation("files"))
    }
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
            Err(err) => return multipart_import_error_response(err),
        };
        if paths.len() >= MAX_IMPORT_FILES {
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
                Err(err) => return multipart_import_error_response(err),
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
