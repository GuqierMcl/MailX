//! Main HTTP API router (`/api/v1/*`), SSE event stream (`/api/v1/events`),
//! Remote MCP mount (`/mcp`), and SPA static asset serving.

mod instance;
mod oidc;
pub mod rpc;
mod sessions;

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
    MAX_IMPORT_FILES, MAX_SIGNATURE_IMAGE_BYTES, MAX_TEMPLATE_ATTACHMENT_BYTES, UpdateDraftRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_stream::wrappers::{BroadcastStream, ReceiverStream};
use tower_http::services::{ServeDir, ServeFile};
use uuid::Uuid;

use crate::auth::{
    AuthError, AuthSessionResponse, CreateMcpTokenRequest, CreatedSession, LocalLoginRequest,
    LocalProof, LocalSetupCompleteRequest, LocalSetupRequest, ValidatedSession,
    build_clear_session_cookie, build_session_set_cookie, effective_cookie_secure, extract_cookie,
    extract_session_cookie, recovery_codes_version, session_cookie_name, verify_csrf_and_origin,
};
use crate::instance_runtime::InstanceRuntime;
use crate::mcp_http;
use crate::mcp_oauth_http;
use crate::state::{AppState, RequestError};

const MAX_UPLOAD_BODY_BYTES: usize = 64 * 1024 * 1024;

pub fn router(state: Arc<AppState>) -> Router {
    let api_router = Router::new()
        .route("/api/v1/healthz", get(healthz))
        .route("/api/v1/readyz", get(readyz))
        // Auth & Session
        .route("/api/v1/auth/session", get(auth_session))
        .route("/api/v1/auth/sessions", get(sessions::list))
        .route("/api/v1/auth/login-alerts/claim", post(sessions::claim))
        .route("/api/v1/auth/login-alerts/ack", post(sessions::ack))
        .route("/api/v1/auth/login-history", get(sessions::history))
        .route(
            "/api/v1/auth/sessions/{id}",
            axum::routing::patch(sessions::rename),
        )
        .route(
            "/api/v1/auth/sessions/{id}/revoke",
            post(sessions::revoke_one),
        )
        .route("/api/v1/auth/logout", post(auth_logout))
        .route(
            "/api/v1/auth/sessions/revoke-others",
            post(sessions::revoke_others),
        )
        .route("/api/v1/auth/oidc/login", get(oidc::login))
        .route("/api/v1/auth/oidc/callback", get(oidc::callback))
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
        .route("/api/v1/auth/local/password", post(auth_change_password))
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
            get(mcp_oauth_http::handle_list_clients).post(mcp_oauth_http::handle_create_client),
        )
        .route(
            "/api/v1/auth/mcp-oauth/clients/{client_id}",
            delete(mcp_oauth_http::handle_revoke_client),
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

    let api_router = api_router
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
        )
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

    let mut api_router = api_router
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BODY_BYTES))
        .with_state(Arc::clone(&state));
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        api_router = api_router.nest(
            "/api/v1/attachment-exports",
            crate::attachment_export::router(state.clone()),
        );
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let owner = state.clone();
        api_router = api_router.route(
            "/api/v1/attachment-exports/settings",
            get(move |headers: HeaderMap| async move {
                match require_authenticated_session_only(&owner, &Method::GET, &headers).await {
                    Ok(_) => api_ok(json!({"supported":false})),
                    Err(response) => *response,
                }
            }),
        );
    }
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
    let api_router = if let Some(static_dir) = &state.config.static_dir {
        let index_file = static_dir.join("index.html");
        // A missing worker must return a plain 404 even with a branded SPA fallback.
        let mut static_router = Router::new().route_service(
            "/mailx-push.js",
            ServeFile::new(static_dir.join("mailx-push.js")),
        );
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
            let index_svc =
                crate::web_branding::StaticDocService::html(base_html, Arc::clone(&state));
            static_router = static_router
                .route_service("/", index_svc.clone())
                .route_service("/index.html", index_svc.clone());
            static_router = static_router.route_service("/oauth/authorize", index_svc.clone());
            let spa_service = ServeDir::new(static_dir)
                .append_index_html_on_directories(false)
                .not_found_service(index_svc);
            static_router = static_router.fallback_service(spa_service);
        } else {
            let spa_service =
                ServeDir::new(static_dir).not_found_service(ServeFile::new(&index_file));
            static_router =
                static_router.route_service("/oauth/authorize", ServeFile::new(&index_file));
            static_router = static_router.fallback_service(spa_service);
        }
        let static_router =
            static_router.layer(axum::middleware::from_fn(apply_static_cache_control));
        api_router.merge(static_router)
    } else {
        api_router
    };
    api_router.layer(axum::middleware::from_fn_with_state(state, check_site))
}

/// Transport endpoints must always address the confirmed resource. Previewing
/// a new site only opens the browser entry needed for local sign-in.
async fn check_site(
    State(state): State<Arc<AppState>>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = request.uri().path();
    let headers = request.headers();
    // An independent reset-owner process can suspend the active identity.
    // Check before selecting the provider or advertising the MCP resource.
    if (path == "/mcp"
        || path.starts_with("/api/v1/auth/")
        || path.starts_with("/api/v1/rpc/instance_")
        || path.starts_with("/api/v1/rpc/mcp_")
        || path.starts_with("/.well-known/oauth-protected-resource"))
        && state.refresh_after_reset().await.is_err()
    {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let settings = state.settings();
    let access = &settings.values.access;
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|peer| peer.0);
    let candidate = settings
        .pending_access()
        .filter(|p| p.access.matches_site(headers, peer, &p.confirmation_origin));
    let policy = candidate.map_or(access, |p| &p.access);
    // Gate methods and preflight before body extraction, including the static consent page.
    let remote = &settings.values.remote_mcp;
    let primary_route = match path {
        "/mcp"
        | "/.well-known/oauth-protected-resource"
        | "/.well-known/oauth-protected-resource/mcp" => Some(remote.enabled()),
        "/api/v1/mcp/oauth/register" | "/oauth/register" => Some(remote.dcr_hosts().is_some()),
        "/api/v1/auth/mcp-tokens" if request.method() == Method::POST => Some(remote.enabled()),
        "/api/v1/auth/mcp-oauth/clients" if request.method() == Method::POST => {
            Some(remote.builtin())
        }
        path if path.starts_with("/.well-known/oauth-")
            || path.starts_with("/oauth/")
            || path.starts_with("/api/v1/mcp/oauth/") =>
        {
            Some(remote.builtin())
        }
        path if path.starts_with("/api/v1/auth/oidc/") => Some(true),
        _ => None,
    };
    if let Some(enabled) = primary_route {
        if !enabled || !access.matches_site(headers, peer, &access.public_origin) {
            return StatusCode::NOT_FOUND.into_response();
        }
    } else if (path.starts_with("/api/") || path.starts_with("/body/"))
        && !matches!(path, "/api/v1/healthz" | "/api/v1/readyz")
    {
        let confirming = matches!(
            path,
            "/api/v1/auth/session"
                | "/api/v1/auth/local/login"
                | "/api/v1/auth/logout"
                | "/api/v1/rpc/instance_get_settings"
                | "/api/v1/rpc/instance_confirm_access"
                | "/api/v1/rpc/instance_cancel_access"
        ) && candidate.is_some();
        let site = if confirming { policy } else { access };
        let body_origin = state.config.body_origin.as_str();
        // An automatic deployment may sit behind an unknown TLS proxy. The
        // browser can still identify the body origin even if the peer cannot.
        let belongs_to_body = !body_origin.is_empty()
            && (site.matches_site(headers, peer, body_origin)
                || (site.public_origin.is_empty()
                    && site.embedding_origin(headers, peer).as_deref() == Some(body_origin)));
        if belongs_to_body || !(access.accepts(headers, peer) || confirming) {
            return auth_err_response(AuthError::CsrfInvalid);
        }
    }
    if path.starts_with("/api/")
        && !matches!(
            path,
            "/api/v1/mcp/oauth/token" | "/api/v1/mcp/oauth/revoke" | "/api/v1/mcp/oauth/register"
        )
    {
        if headers.contains_key(header::ORIGIN)
            && !matches!(
                *request.method(),
                Method::GET | Method::HEAD | Method::OPTIONS
            )
            && crate::access::browser_origin(headers).is_none()
        {
            return auth_err_response(AuthError::CsrfInvalid);
        }
        // A GET through an unconfigured HTTPS proxy can omit Origin. A
        // matching Referer identifies the site even after HTTPS sign-out.
        let secure = effective_cookie_secure(headers, peer, policy)
            || (policy.public_origin.is_empty()
                && !headers.contains_key(header::ORIGIN)
                && policy.embedding_origin(headers, peer).map_or_else(
                    || extract_cookie(headers, crate::auth::SECURE_SESSION_COOKIE_NAME).is_some(),
                    |origin| origin.starts_with("https://"),
                ));
        select_session_cookie(request.headers_mut(), secure);
    }
    request.extensions_mut().insert(settings);
    next.run(request).await
}

// A Secure cookie cannot be replaced over HTTP. A trial HTTPS login must not
// revoke or shadow the HTTP session needed to cancel the trial.
fn select_session_cookie(headers: &mut HeaderMap, secure: bool) {
    let other = session_cookie_name(!secure);
    if extract_cookie(headers, other).is_none() {
        return;
    }
    let cookies = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .map(str::trim)
        .filter(|pair| {
            pair.split_once('=')
                .is_some_and(|(name, _)| name.trim() != other)
        })
        .collect::<Vec<_>>()
        .join("; ");
    headers.remove(header::COOKIE);
    if let Ok(mut value) = header::HeaderValue::from_str(&cookies) {
        value.set_sensitive(true);
        headers.insert(header::COOKIE, value);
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
            if path == "/mailx-push.js"
                || is_html_entry_path(&path)
                || is_html_content_type(resp.headers())
            {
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
    runtime: &Arc<InstanceRuntime>,
    command: &str,
    payload: Value,
) -> Response {
    let body_session = crate::body_server::BodySession {
        state,
        hash: session_hash,
        origin: None,
        access: &state.settings().values.access,
    };
    match rpc::dispatch(runtime, body_session, command, payload).await {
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
        AuthError::CsrfInvalid | AuthError::InvalidPrepareToken => StatusCode::FORBIDDEN,
        AuthError::SetupUnavailable
        | AuthError::RevisionConflict
        | AuthError::SessionUnavailable => StatusCode::CONFLICT,
        AuthError::RateLimited { .. } => StatusCode::TOO_MANY_REQUESTS,
        AuthError::Validation(_) | AuthError::InvalidSetting(_) => StatusCode::BAD_REQUEST,
        AuthError::OidcUnavailable => StatusCode::SERVICE_UNAVAILABLE,
        AuthError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let message = match &err {
        AuthError::Internal(_) => "Authentication service unavailable.".to_owned(),
        _ => err.message(),
    };
    let field = match &err {
        AuthError::InvalidSetting(field) => Some(*field),
        _ => None,
    };
    let mut resp = (
        status,
        Json(json!({
            "ok": false,
            "requestId": Uuid::new_v4().hyphenated().to_string(),
            "error": {
                "code": err.code(),
                "message": message,
                "field": field,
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

fn core_unavailable() -> Response {
    api_err(
        StatusCode::SERVICE_UNAVAILABLE,
        AppError::new(ErrorCode::CoreNotReady),
    )
}

pub(crate) async fn require_authenticated_runtime(
    state: &AppState,
    method: &Method,
    headers: &HeaderMap,
) -> Result<(ValidatedSession, Arc<InstanceRuntime>), Response> {
    let session = require_authenticated_session_only(state, method, headers)
        .await
        .map_err(|response| *response)?;
    let runtime = state.ready_runtime().ok_or_else(core_unavailable)?;
    Ok((session, runtime))
}

pub(crate) async fn require_authenticated_session_only(
    state: &AppState,
    method: &Method,
    headers: &HeaderMap,
) -> Result<ValidatedSession, Box<Response>> {
    let Some(raw_cookie) = extract_session_cookie(headers) else {
        return Err(Box::new(auth_err_response(AuthError::Unauthenticated)));
    };
    let session = state
        .run_auth(move |auth| auth.validate_session(&raw_cookie))
        .await
        .map_err(|e| Box::new(auth_err_response(e)))?
        .ok_or_else(|| Box::new(auth_err_response(AuthError::Unauthenticated)))?;

    verify_csrf_and_origin(
        method,
        headers,
        state.settings().access_for(headers),
        Some(&session.csrf_token),
    )
    .map_err(|e| Box::new(auth_err_response(e)))?;

    Ok(session)
}

async fn build_session_dto(
    state: &AppState,
    session: Option<&ValidatedSession>,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
) -> Result<AuthSessionResponse, AuthError> {
    let setup_required = session.is_none() && !state.run_auth(|auth| auth.has_owner()).await?;
    let settings = state.settings();
    let access = &settings.values.access;
    let provider = settings
        .provider
        .as_ref()
        .filter(|_| access.matches_site(headers, peer, &access.public_origin));
    Ok(AuthSessionResponse {
        authenticated: session.is_some(),
        expires_at: session.map(|s| s.expires_at),
        oidc_enabled: provider.is_some(),
        confirmation_only: !access.accepts(headers, peer),
        oidc_provider_name: provider.map(|c| c.client.provider_name.clone()),
        setup_required,
        body_origin: session.map(|_| state.config.body_origin.clone()),
        csrf_token: session.map(|s| s.csrf_token.clone()),
        owner: session.map(|s| s.owner.clone()),
        instance_id: session.map(|_| state.instance_id().to_string()),
        login_method: session.map(|s| s.login_method.clone()),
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
    let server = Arc::clone(&state);
    let status = state
        .run_auth(move |auth| {
            auth.refresh_after_reset(&server)?;
            auth.ready_check().map_err(AuthError::Internal)
        })
        .await
        .ok()
        .and_then(|_| state.lifecycle.readiness());
    match status {
        Some(status) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({ "ok": true, "status": status })),
        )
            .into_response(),
        None => (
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

async fn auth_session(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    let validated = match extract_session_cookie(&headers) {
        Some(cookie) => match state
            .run_auth(move |auth| auth.validate_session(&cookie))
            .await
        {
            Ok(s) => s,
            Err(e) => return auth_err_response(e),
        },
        None => None,
    };
    match build_session_dto(&state, validated.as_ref(), &headers, peer.map(|p| p.0.0)).await {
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
    let lifecycle = Arc::clone(&state.lifecycle);
    if let Some(raw_cookie) = extract_session_cookie(&headers)
        && let Err(err) = state
            .run_auth(move |auth| {
                auth.revoke_session_cookie(&raw_cookie)?;
                if let Some(runtime) = lifecycle.ready() {
                    runtime
                        .body_store
                        .revoke_sessions(|hash| hash == session.session_hash);
                    runtime.emit_sse("web-session-changed", json!({}));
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
        state.settings().access_for(&headers),
    );
    let mut resp = api_ok(json!({ "loggedOut": true }));
    if let Ok(hv) = header::HeaderValue::from_str(&build_clear_session_cookie(secure)) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

fn attach_session_cookie(mut resp: Response, created: &CreatedSession, secure: bool) -> Response {
    let remaining = created
        .expires_at
        .saturating_sub(chrono::Utc::now().timestamp());
    let cookie = build_session_set_cookie(&created.cookie_value, secure, remaining);
    if let Ok(value) = header::HeaderValue::from_str(&cookie) {
        resp.headers_mut().append(header::SET_COOKIE, value);
    }
    resp
}

async fn auth_local_setup_prepare(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<LocalSetupRequest>,
) -> Response {
    if let Err(e) = verify_csrf_and_origin(
        &Method::POST,
        &headers,
        state.settings().access_for(&headers),
        None,
    ) {
        return auth_err_response(e);
    }
    let issuer_label = state
        .branding
        .brand_name
        .clone()
        .unwrap_or_else(|| "MailX".to_owned());
    match state
        .run_auth(move |auth| {
            auth.prepare_owner_setup(&req.email, &req.display_name, &req.password, &issuer_label)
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
    if let Err(e) = verify_csrf_and_origin(
        &Method::POST,
        &headers,
        state.settings().access_for(&headers),
        None,
    ) {
        return auth_err_response(e);
    }
    let source = login_source(
        &headers,
        peer.as_ref().map(|p| p.0.0),
        state.settings().access_for(&headers),
    );
    let (created, recovery_codes) = match state
        .register_owner(move |auth| {
            auth.complete_owner_setup(&req.prepare_token, &req.totp_code, &source)
        })
        .await
    {
        Ok(res) => res,
        Err(e) => return auth_err_response(e),
    };

    session_response(
        &state,
        created,
        Some(recovery_codes),
        &headers,
        peer.map(|p| p.0.0),
    )
    .await
}

async fn auth_local_setup(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(req): Json<LocalSetupRequest>,
) -> Response {
    if let Err(e) = verify_csrf_and_origin(
        &Method::POST,
        &headers,
        state.settings().access_for(&headers),
        None,
    ) {
        return auth_err_response(e);
    }
    let source = login_source(
        &headers,
        peer.as_ref().map(|p| p.0.0),
        state.settings().access_for(&headers),
    );
    let created = match state
        .register_owner(move |auth| auth.setup_password_only(&req, &source))
        .await
    {
        Ok(created) => created,
        Err(e) => return auth_err_response(e),
    };
    session_response(
        &state,
        created,
        Some(Vec::new()),
        &headers,
        peer.map(|p| p.0.0),
    )
    .await
}

fn login_source(
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    access: &crate::access::Access,
) -> crate::auth::sessions::LoginSource {
    crate::auth::sessions::LoginSource::new(
        extract_client_ip(headers, peer, access),
        headers
            .get(header::USER_AGENT)
            .and_then(|s| s.to_str().ok())
            .unwrap_or_default(),
    )
}

pub(crate) fn extract_client_ip(
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    config: &crate::access::Access,
) -> String {
    let Some(peer_addr) = peer else {
        return "unknown".to_owned();
    };
    if config.is_trusted_proxy(peer_addr.ip())
        && let Some(xff) = crate::access::single_header(headers, "x-forwarded-for")
    {
        let Ok(parsed_ips) = xff
            .split(',')
            .map(|hop| hop.trim().parse::<std::net::IpAddr>())
            .collect::<Result<Vec<_>, _>>()
        else {
            return peer_addr.ip().to_string();
        };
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
    let snapshot = state.settings();
    let access = snapshot.access_for(&headers);
    if let Err(e) = verify_csrf_and_origin(&Method::POST, &headers, access, None) {
        return auth_err_response(e);
    }
    let peer_addr = peer.map(|axum::extract::Extension(ConnectInfo(addr))| addr);
    let source = login_source(&headers, peer_addr, access);
    let prev_cookie = extract_session_cookie(&headers);

    let created = match state
        .run_login(prev_cookie, move |auth, previous| {
            auth.login_local_with_lifetime(
                &req.email,
                &req.password,
                req.totp_code.as_deref(),
                &source,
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
    if let Some(pending) = snapshot.pending_access().filter(|p| {
        p.matches_target(&headers)
            && p.access
                .matches_site(&headers, peer_addr, &p.confirmation_origin)
    }) {
        pending.note_login(&validated);
    }
    let session_dto = match build_session_dto(&state, Some(&validated), &headers, peer_addr).await {
        Ok(d) => d,
        Err(e) => return auth_err_response(e),
    };

    let resp = api_ok(session_dto);
    let secure = effective_cookie_secure(&headers, peer_addr, access);
    attach_session_cookie(resp, &created, secure)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChangePasswordRequest {
    password: String,
    totp_code: Option<String>,
    new_password: String,
}

async fn auth_change_password(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(req): Json<ChangePasswordRequest>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(session) => session,
        Err(resp) => return *resp,
    };
    let peer_addr = peer.map(|p| p.0.0);
    let client_ip = extract_client_ip(&headers, peer_addr, state.settings().access_for(&headers));
    let proof = LocalProof {
        password: req.password,
        totp_code: req.totp_code,
    };
    match state
        .run_factor_change(session, move |auth, session| {
            auth.change_password(session, &proof, &req.new_password, &client_ip)
        })
        .await
    {
        Ok(created) => session_response(&state, created, None, &headers, peer_addr).await,
        Err(err) => auth_err_response(err),
    }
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

async fn auth_totp_prepare(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(proof): Json<LocalProof>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(session) => session,
        Err(resp) => return *resp,
    };
    let client_ip = extract_client_ip(
        &headers,
        peer.map(|p| p.0.0),
        state.settings().access_for(&headers),
    );
    let issuer = state
        .branding
        .brand_name
        .clone()
        .unwrap_or_else(|| "MailX".to_owned());
    match state
        .run_auth(move |auth| auth.prepare_enrollment(&session, &proof, &client_ip, &issuer))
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
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(session) => session,
        Err(resp) => return *resp,
    };
    match state
        .run_factor_change(session, move |auth, session| {
            auth.complete_enrollment(session, &req.prepare_token, &req.totp_code)
        })
        .await
    {
        Ok((created, codes)) => {
            session_response(&state, created, Some(codes), &headers, peer.map(|p| p.0.0)).await
        }
        Err(err) => auth_err_response(err),
    }
}

async fn auth_totp_disable(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::extract::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(proof): Json<LocalProof>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(session) => session,
        Err(resp) => return *resp,
    };
    let peer_addr = peer.map(|p| p.0.0);
    let client_ip = extract_client_ip(&headers, peer_addr, state.settings().access_for(&headers));
    match state
        .run_factor_change(session, move |auth, session| {
            auth.disable_totp(session, &proof, &client_ip)
        })
        .await
    {
        Ok(created) => session_response(&state, created, None, &headers, peer_addr).await,
        Err(err) => auth_err_response(err),
    }
}

async fn session_response(
    state: &Arc<AppState>,
    created: CreatedSession,
    codes: Option<Vec<String>>,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
) -> Response {
    let secure = effective_cookie_secure(headers, peer, state.settings().access_for(headers));
    let session = match build_session_dto(state, Some(&created.validated()), headers, peer).await {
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
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(session) => session,
        Err(resp) => return *resp,
    };
    let client_ip = extract_client_ip(
        &headers,
        peer.map(|p| p.0.0),
        state.settings().access_for(&headers),
    );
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

async fn auth_list_mcp_tokens(
    State(state): State<Arc<AppState>>,
    axum::Extension(snapshot): axum::Extension<Arc<crate::auth::settings::InstanceSettings>>,
    headers: HeaderMap,
) -> Response {
    if let Err(error) = require_authenticated_session_only(&state, &Method::GET, &headers).await {
        return *error;
    }
    match state.run_auth(move |auth| auth.list_mcp_tokens()).await {
        Ok(tokens) => api_ok(json!({
            "endpoint": snapshot.mcp_resource(),
            "enabled": snapshot.values.remote_mcp.enabled(),
            "tokens": tokens,
        })),
        Err(e) => auth_err_response(e),
    }
}

async fn auth_create_mcp_token(
    State(state): State<Arc<AppState>>,
    axum::Extension(snapshot): axum::Extension<Arc<crate::auth::settings::InstanceSettings>>,
    headers: HeaderMap,
    Json(req): Json<CreateMcpTokenRequest>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(session) => session,
        Err(error) => return *error,
    };
    match state
        .run_auth(move |auth| {
            auth.create_mcp_token(snapshot.mcp_revision, &session, &req.name, req.ttl_days)
        })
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
        Ok(session) => session,
        Err(error) => return *error,
    };
    match state
        .run_auth(move |auth| auth.revoke_mcp_token(&session, &token_id))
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
    origin: String,
    session: ValidatedSession,
    changes: tokio::sync::watch::Receiver<()>,
    initial: Option<Event>,
    headers: HeaderMap,
    peer: Option<SocketAddr>,
    events: BroadcastStream<crate::instance_runtime::SsePayload>,
}

impl SessionEvents {
    async fn next(mut self) -> Option<(Result<Event, Infallible>, Self)> {
        loop {
            let notifications = self.state.ready_runtime()?.notifications.clone();
            let remaining_ms = self
                .session
                .expires_at
                .saturating_mul(1000)
                .saturating_sub(chrono::Utc::now().timestamp_millis());
            if remaining_ms <= 0 {
                return None;
            }
            let event = if let Some(initial) = self.initial.take() {
                Some(initial)
            } else {
                // Recheck idle streams periodically. A reset from a separate CLI process
                // cannot signal this connection, so every delivery also checks SQLite.
                let delay = Duration::from_millis(remaining_ms.min(30_000) as u64);
                tokio::select! {
                    biased;
                    changed = self.changes.changed() => {
                        changed.ok()?;
                        None
                    }
                    _ = tokio::time::sleep(delay) => None,
                    item = self.events.next() => Some(match item? {
                        Ok(payload) => {
                            let event=Event::default().id(payload.id.to_string());
                            if let Some(notice)=payload.routes.as_ref().and_then(|routes|routes.notice(&notifications,&self.session,&self.origin)) {
                                event.event("mailx-notice").data(notice.to_string())
                            } else {
                                event.event("mailx-state").data(json!({"event":payload.event,"payload":payload.data}).to_string())
                            }
                        },
                        Err(_) => Event::default().event("resync").data(r#"{"lagged":true}"#),
                    }),
                }
            };
            let hash = self.session.session_hash.clone();
            if !self
                .state
                .run_auth(move |auth| auth.session_is_active(&hash))
                .await
                .ok()?
                || !self
                    .state
                    .settings()
                    .values
                    .access
                    .accepts(&self.headers, self.peer)
            {
                return None;
            }
            if let Some(event) = event {
                self.state.ready_runtime()?;
                return Some((Ok(event), self));
            }
        }
    }
}

async fn sse_events(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    let changes = state.subscribe_session_changes();
    let (session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(pair) => pair,
            Err(resp) => return resp,
        };

    let reconnected = headers.contains_key("last-event-id");
    let rx = runtime.subscribe_sse();
    let initial_data = json!({ "reconnected": reconnected });
    let mut site = HeaderMap::new();
    for name in ["host", "x-forwarded-proto"] {
        for value in headers.get_all(name) {
            site.append(name, value.clone());
        }
    }
    let source = SessionEvents {
        origin: state
            .settings()
            .values
            .access
            .embedding_origin(&headers, peer.as_ref().map(|p| p.0.0))
            .unwrap_or_default(),
        headers: site,
        peer: peer.map(|p| p.0.0),
        initial: Some(
            Event::default()
                .event("ready")
                .data(initial_data.to_string()),
        ),
        state,
        session,
        changes,
        events: BroadcastStream::new(rx),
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
    if let Err(response) = require_authenticated_session_only(&state, &Method::GET, &headers).await
    {
        return *response;
    }
    api_ok(state.startup_status())
}

async fn startup_retry(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(response) = require_authenticated_session_only(&state, &Method::POST, &headers).await
    {
        return *response;
    }
    api_ok(state.retry_startup())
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeleteDraftQuery {
    expected_revision: Option<u32>,
}

async fn drafts_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<DeleteDraftQuery>,
) -> Response {
    let mut args = json!({ "id": id });
    if let Some(revision) = query.expected_revision {
        args["expectedRevision"] = revision.into();
    }
    authenticated_rpc(&state, &Method::DELETE, &headers, "drafts_delete", args).await
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ExpectedRevisionQuery {
    expected_revision: u32,
}

// A request may spend minutes reading the body. Authorize before buffering or
// staging files, then check the live session and site again before using Core.
struct Upload {
    state: Arc<AppState>,
    headers: HeaderMap,
    peer: Option<SocketAddr>,
}

impl axum::extract::FromRequestParts<Arc<AppState>> for Upload {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut http::request::Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Response> {
        require_authenticated_runtime(state, &Method::POST, &parts.headers).await?;
        Ok(Self {
            state: Arc::clone(state),
            headers: parts.headers.clone(),
            peer: parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|peer| peer.0),
        })
    }
}

impl Upload {
    async fn finish(self) -> Result<Arc<InstanceRuntime>, Response> {
        let (_, runtime) =
            require_authenticated_runtime(&self.state, &Method::POST, &self.headers).await?;
        if !self
            .state
            .settings()
            .values
            .access
            .accepts(&self.headers, self.peer)
        {
            return Err(auth_err_response(AuthError::CsrfInvalid));
        }
        Ok(runtime)
    }

    fn is_multipart(&self) -> bool {
        self.headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("multipart/form-data"))
    }

    async fn read_images(
        &self,
        req: axum::extract::Request,
        max_bytes: u64,
    ) -> Result<Vec<(String, Vec<u8>)>, Response> {
        if self.is_multipart() {
            let multipart = Multipart::from_request(req, &self.state)
                .await
                .map_err(|_| api_err(StatusCode::BAD_REQUEST, AppError::validation("files")))?;
            return read_files(multipart, "image.png", max_bytes).await;
        }
        let file_name = self
            .headers
            .get("x-mailx-file-name")
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| percent_encoding::percent_decode_str(raw).decode_utf8().ok())
            .map(|s| s.into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "image.png".to_owned());
        let limit = max_bytes.min(MAX_UPLOAD_BODY_BYTES as u64) as usize;
        let bytes = axum::body::to_bytes(req.into_body(), limit)
            .await
            .map_err(|_| {
                api_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    AppError::new(ErrorCode::AttachmentTooLarge),
                )
            })?;
        Ok(vec![(file_name, bytes.to_vec())])
    }
}

async fn read_files(
    mut multipart: Multipart,
    fallback_name: &str,
    max_bytes: u64,
) -> Result<Vec<(String, Vec<u8>)>, Response> {
    let mut files = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(multipart_error_response)?
    {
        let name = field.file_name().unwrap_or(fallback_name).to_owned();
        let bytes = field.bytes().await.map_err(multipart_error_response)?;
        if bytes.len() as u64 > max_bytes {
            return Err(api_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                AppError::new(ErrorCode::AttachmentTooLarge),
            ));
        }
        files.push((name, bytes.to_vec()));
    }
    if files.is_empty() {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            AppError::validation("files"),
        ));
    }
    Ok(files)
}

async fn drafts_upload_attachments(
    upload: Upload,
    AxumPath(draft_id): AxumPath<String>,
    Query(query): Query<ExpectedRevisionQuery>,
    multipart: Multipart,
) -> Response {
    let files = match read_files(multipart, "attachment.bin", MAX_UPLOAD_BODY_BYTES as u64).await {
        Ok(files) => files,
        Err(response) => return response,
    };
    let runtime = match upload.finish().await {
        Ok(runtime) => runtime,
        Err(response) => return response,
    };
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
    upload: Upload,
    AxumPath(draft_id): AxumPath<String>,
    Query(query): Query<ExpectedRevisionQuery>,
    req: axum::extract::Request,
) -> Response {
    let files = match upload.read_images(req, MAX_UPLOAD_BODY_BYTES as u64).await {
        Ok(files) => files,
        Err(response) => return response,
    };
    let runtime = match upload.finish().await {
        Ok(runtime) => runtime,
        Err(response) => return response,
    };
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
    move_batch: Option<mailx_core::MoveBatchKey>,
    #[serde(default)]
    load_remote_images: bool,
    #[serde(default)]
    translation: Option<String>,
    #[serde(default)]
    expected_revision: Option<u32>,
}

async fn emails_prepare_body(
    State(state): State<Arc<AppState>>,
    axum::Extension(checked): axum::Extension<Arc<crate::auth::settings::InstanceSettings>>,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    AxumPath(email_id): AxumPath<String>,
    body_bytes: Bytes,
) -> Response {
    let (session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let peer = peer.map(|axum::Extension(ConnectInfo(addr))| addr);
    let origin = checked.values.access.embedding_origin(&headers, peer);
    let body_session = crate::body_server::BodySession {
        origin: origin.as_deref(),
        access: &checked.values.access,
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

    if let Some(batch) = args.move_batch {
        if args.expected_revision.is_some() || args.translation.is_some() || args.load_remote_images
        {
            return api_err(StatusCode::BAD_REQUEST, AppError::validation("request"));
        }
        let original = mailx_core::MoveOriginal { email_id, batch };
        return match runtime
            .body_store
            .prepare_move(body_session, &runtime.core, original)
            .await
        {
            Ok(prepared) => api_ok(prepared),
            Err(RequestError::Auth(err)) => auth_err_response(err),
            Err(RequestError::App(err)) => api_err(StatusCode::NOT_FOUND, err),
        };
    }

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

async fn e2ee_backup_preview(upload: Upload, multipart: Multipart) -> Response {
    let (bytes, meta_json) = match read_backup_multipart(multipart).await {
        Ok(pair) => pair,
        Err(err) => return api_err(StatusCode::BAD_REQUEST, err),
    };
    let meta: WebBackupPreviewMeta = match serde_json::from_str(&meta_json) {
        Ok(m) => m,
        Err(_) => return api_err(StatusCode::BAD_REQUEST, AppError::validation("request")),
    };
    let runtime = match upload.finish().await {
        Ok(runtime) => runtime,
        Err(response) => return response,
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

async fn e2ee_backup_import(upload: Upload, multipart: Multipart) -> Response {
    let (bytes, meta_json) = match read_backup_multipart(multipart).await {
        Ok(pair) => pair,
        Err(err) => return api_err(StatusCode::BAD_REQUEST, err),
    };
    let meta: WebBackupImportMeta = match serde_json::from_str(&meta_json) {
        Ok(m) => m,
        Err(_) => return api_err(StatusCode::BAD_REQUEST, AppError::validation("request")),
    };
    let runtime = match upload.finish().await {
        Ok(runtime) => runtime,
        Err(response) => return response,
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

async fn signatures_upload_images(upload: Upload, req: axum::extract::Request) -> Response {
    let multiple = upload.is_multipart();
    let files = match upload.read_images(req, MAX_SIGNATURE_IMAGE_BYTES).await {
        Ok(files) => files,
        Err(response) => return response,
    };
    let runtime = match upload.finish().await {
        Ok(runtime) => runtime,
        Err(response) => return response,
    };
    let rt_clone = Arc::clone(&runtime);
    let result = runtime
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
    match result {
        Ok(staged) if multiple => api_ok(staged),
        Ok(staged) => api_ok(staged.first()),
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

async fn templates_upload_attachments(upload: Upload, multipart: Multipart) -> Response {
    let files = match read_files(multipart, "attachment.bin", MAX_TEMPLATE_ATTACHMENT_BYTES).await {
        Ok(files) => files,
        Err(response) => return response,
    };
    let runtime = match upload.finish().await {
        Ok(runtime) => runtime,
        Err(response) => return response,
    };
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
    axum::Extension(checked): axum::Extension<Arc<crate::auth::settings::InstanceSettings>>,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    AxumPath(command): AxumPath<String>,
    body_bytes: Bytes,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(session) => session,
        Err(response) => return *response,
    };
    let payload: Value = if body_bytes.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(&body_bytes) {
            Ok(v) => v,
            Err(_) => return api_err(StatusCode::BAD_REQUEST, AppError::validation("request")),
        }
    };
    let peer = peer.map(|axum::Extension(ConnectInfo(addr))| addr);
    if command.starts_with("instance_") {
        return instance::settings(&state, session, headers, peer, &command, payload).await;
    }
    if matches!(
        command.as_str(),
        "app_get_startup_status" | "app_retry_startup" | "updater_get_state" | "updater_check"
    ) {
        if let Err(error) = mailx_host_rpc::parse_args::<mailx_host_rpc::EmptyArgs>(payload) {
            return api_err(StatusCode::OK, error);
        }
        return match command.as_str() {
            "app_retry_startup" => api_ok(state.retry_startup()),
            "updater_get_state" => api_ok(state.updater.snapshot()),
            "updater_check" => api_ok(state.updater.check(true).await),
            _ => api_ok(state.startup_status()),
        };
    }
    let Some(runtime) = state.ready_runtime() else {
        return core_unavailable();
    };
    let origin = checked.values.access.embedding_origin(&headers, peer);
    let body_session = crate::body_server::BodySession {
        state: &state,
        hash: &session.session_hash,
        origin: origin.as_deref(),
        access: &checked.values.access,
    };
    match rpc::dispatch(&runtime, body_session, &command, payload).await {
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

fn multipart_error_response(err: axum::extract::multipart::MultipartError) -> Response {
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
    upload: Upload,
    AxumPath(folder_id): AxumPath<String>,
    mut multipart: Multipart,
) -> Response {
    use tokio::io::AsyncWriteExt as _;

    let import_dir = upload
        .state
        .lifecycle
        .mail_dir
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
            Err(err) => return multipart_error_response(err),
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
                Err(err) => return multipart_error_response(err),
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
    let runtime = match upload.finish().await {
        Ok(runtime) => runtime,
        Err(response) => return response,
    };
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
