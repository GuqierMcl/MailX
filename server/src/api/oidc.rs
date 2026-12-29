//! Host-only OpenID Connect sign-in and verified binding callbacks.
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use http::{HeaderMap, StatusCode, header};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{api_ok, attach_session_cookie, auth_err_response, extract_client_ip};
use crate::auth::binding::{CandidateInput, Purpose, require_local, require_main_site};
use crate::auth::oidc::{BINDING_PREFIX, OidcAuthProvider, TokenError, sanitize_return_to};
use crate::auth::settings::InstanceSettings;
use crate::auth::{
    AuthError, LocalProof, OIDC_TX_TTL_SECS, OidcTxState, ValidatedSession, extract_cookie,
    oidc_tx_cookie, oidc_tx_cookie_name, session_cookie_name,
};
use crate::state::AppState;

const BIND_FAILED: &str = "/#oidc-binding-failed";
const LOGIN_FAILED: &str = "/?auth_error=oidc_verification_failed";

#[derive(Deserialize, Default)]
pub(super) struct OidcLoginQuery {
    #[serde(default)]
    return_to: Option<String>,
}

fn redirect_found(location: &str) -> Response {
    (
        StatusCode::FOUND,
        [
            (header::LOCATION, location),
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BeginBinding {
    config: CandidateInput,
    proof: LocalProof,
}

pub(super) async fn begin_binding(
    state: &Arc<AppState>,
    session: ValidatedSession,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    revision: u32,
    payload: Value,
) -> Result<Response, AuthError> {
    require_local(&session)?;
    let snapshot = state.settings();
    if snapshot.revision != revision {
        return Err(AuthError::RevisionConflict);
    }
    let access = &snapshot.values.access;
    let callback = require_main_site(access, headers, peer)?;
    let request: BeginBinding =
        serde_json::from_value(payload).map_err(|_| AuthError::InvalidSetting("oidcBinding"))?;
    let provider = Arc::new(request.config.prepare(&snapshot, callback)?);
    let ip = extract_client_ip(headers, peer, access);
    let session = state
        .run_auth(move |auth| {
            auth.with_local_proof(&session, &request.proof, &ip, |_, _| {
                if auth.settings().revision != revision {
                    return Err(AuthError::RevisionConflict);
                }
                Ok(())
            })?;
            Ok(session)
        })
        .await?;
    authorize(
        state,
        &snapshot,
        &provider,
        Purpose::Bind {
            session,
            provider: Arc::clone(&provider),
        },
    )
    .await
}

pub(super) async fn login(
    State(state): State<Arc<AppState>>,
    axum::Extension(snapshot): axum::Extension<Arc<InstanceSettings>>,
    Query(query): Query<OidcLoginQuery>,
) -> Response {
    let Some(provider) = snapshot.provider.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let purpose = Purpose::Login(sanitize_return_to(query.return_to.as_deref()));
    match authorize(&state, &snapshot, provider, purpose).await {
        Ok(response) => response,
        Err(AuthError::OidcUnavailable) => redirect_found("/?auth_error=oidc_unavailable"),
        Err(AuthError::RevisionConflict) => redirect_found("/?auth_error=oidc_login_failed"),
        Err(error) => auth_err_response(error),
    }
}

async fn authorize(
    state: &Arc<AppState>,
    snapshot: &InstanceSettings,
    provider: &OidcAuthProvider,
    purpose: Purpose,
) -> Result<Response, AuthError> {
    let request = provider
        .authorize(matches!(purpose, Purpose::Bind { .. }))
        .await
        .map_err(|_| AuthError::OidcUnavailable)?;
    let secure = snapshot.values.access.public_origin.starts_with("https://");
    let cookie = oidc_tx_cookie(&request.state, Some(&request.browser_token), secure);
    let revision = snapshot.revision;
    let (url, binding_id) = state
        .run_auth(move |auth| {
            let id = auth.save_authorization(revision, &request, purpose)?;
            Ok((request.url, id))
        })
        .await?;
    let mut response = if let Some(id) = binding_id {
        let weak = Arc::downgrade(state);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(OIDC_TX_TTL_SECS as u64)).await;
            if let Some(state) = weak.upgrade() {
                let _ = state.run_auth(move |auth| auth.discard_binding(id)).await;
            }
        });
        api_ok(json!({ "authorizationUrl": url }))
    } else {
        redirect_found(&url)
    };
    let value = header::HeaderValue::from_str(&cookie).map_err(|_| AuthError::OidcUnavailable)?;
    response.headers_mut().append(header::SET_COOKIE, value);
    Ok(response)
}

#[derive(Deserialize)]
pub(super) struct Callback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    iss: Option<String>,
}

pub(super) async fn callback(
    State(state): State<Arc<AppState>>,
    axum::Extension(snapshot): axum::Extension<Arc<InstanceSettings>>,
    headers: HeaderMap,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<SocketAddr>>>,
    Query(query): Query<Callback>,
) -> Response {
    let Some(raw_state) = query.state else {
        return redirect_found(LOGIN_FAILED);
    };
    let failure = if raw_state.starts_with(BINDING_PREFIX) {
        BIND_FAILED
    } else if snapshot.provider.is_none() {
        "/?auth_error=oidc_disabled"
    } else {
        LOGIN_FAILED
    };
    let code = query
        .code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if code.is_none() && query.error.is_none() {
        return redirect_found(failure);
    }
    let secure = snapshot.values.access.public_origin.starts_with("https://");
    let browser = extract_cookie(&headers, &oidc_tx_cookie_name(&raw_state));
    let clear_cookie = oidc_tx_cookie(&raw_state, None, secure);
    let Ok(Some(tx)) = state
        .run_auth(move |auth| auth.consume_oidc_tx_bound(&raw_state, browser.as_deref()))
        .await
    else {
        return redirect_found(failure);
    };
    let code = code.filter(|_| query.error.is_none());
    let cookie = extract_cookie(&headers, session_cookie_name(secure));
    let mut response = match tx.binding_id.as_deref() {
        Some(id) => {
            let Ok(id) = id.parse() else {
                return redirect_found(BIND_FAILED);
            };
            let result =
                complete_binding(&state, &tx, id, cookie, code, query.iss.as_deref()).await;
            if result.is_err() {
                let _ = state.run_auth(move |auth| auth.discard_binding(id)).await;
                redirect_found(BIND_FAILED)
            } else {
                redirect_found("/#oidc-binding")
            }
        }
        None if query.error.as_deref() == Some("access_denied") => {
            redirect_found("/?auth_error=access_denied")
        }
        // Provider errors consume the transaction but do not establish a credential failure.
        None if query.error.is_some() => redirect_found(LOGIN_FAILED),
        None => {
            complete_login(
                &state,
                &snapshot,
                tx,
                cookie,
                code,
                query.iss.as_deref(),
                super::login_source(&headers, peer.map(|p| p.0.0), &snapshot.values.access),
            )
            .await
        }
    };
    if let Ok(value) = header::HeaderValue::from_str(&clear_cookie) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

#[derive(Debug, PartialEq, Eq)]
enum VerificationError {
    InvalidIdentity,
    ExpiredTransaction,
    Unavailable,
}

fn verified_subject(
    result: Result<String, TokenError>,
    expires_at: i64,
    now: i64,
) -> Result<String, VerificationError> {
    // A callback may have been valid when received but expired during the exchange.
    if now >= expires_at {
        return Err(VerificationError::ExpiredTransaction);
    }
    result.map_err(|error| match error {
        TokenError::Invalid => VerificationError::InvalidIdentity,
        TokenError::Unavailable | TokenError::InsufficientScope => VerificationError::Unavailable,
    })
}

async fn verify(
    provider: &OidcAuthProvider,
    tx: &OidcTxState,
    code: Option<&str>,
    issuer: Option<&str>,
) -> Result<String, VerificationError> {
    if issuer.is_some_and(|iss| iss != provider.issuer()) {
        return Err(VerificationError::InvalidIdentity);
    }
    let code = code.ok_or(VerificationError::Unavailable)?;
    let result = provider.authenticate(code, tx).await;
    verified_subject(result, tx.expires_at, Utc::now().timestamp())
}

async fn complete_binding(
    state: &AppState,
    tx: &OidcTxState,
    id: Uuid,
    cookie: Option<String>,
    code: Option<&str>,
    issuer: Option<&str>,
) -> Result<(), AuthError> {
    let cookie = cookie.ok_or(AuthError::Unauthenticated)?;
    let session = state
        .run_auth(move |auth| auth.validate_session(&cookie))
        .await?
        .ok_or(AuthError::Unauthenticated)?;
    let snapshot = state.settings();
    let pending = snapshot
        .binding_for(&session)
        .filter(|p| p.id == id)
        .ok_or(AuthError::RevisionConflict)?;
    let subject =
        verify(&pending.provider, tx, code, issuer)
            .await
            .map_err(|error| match error {
                VerificationError::Unavailable => AuthError::OidcUnavailable,
                VerificationError::ExpiredTransaction | VerificationError::InvalidIdentity => {
                    AuthError::InvalidCredentials
                }
            })?;
    state
        .run_auth(move |auth| auth.verify_binding(&session, id, subject))
        .await
}

async fn complete_login(
    state: &AppState,
    snapshot: &InstanceSettings,
    tx: OidcTxState,
    cookie: Option<String>,
    code: Option<&str>,
    issuer: Option<&str>,
    source: crate::auth::sessions::LoginSource,
) -> Response {
    let Some(provider) = snapshot.provider.as_ref() else {
        return redirect_found(LOGIN_FAILED);
    };
    let subject = match verify(provider, &tx, code, issuer).await {
        Ok(subject) => subject,
        Err(error) => {
            if error == VerificationError::InvalidIdentity {
                let _ = state
                    .run_auth(move |auth| auth.record_oidc_failure(&source))
                    .await;
            }
            return redirect_found(LOGIN_FAILED);
        }
    };
    let issuer = provider.issuer().to_owned();
    let revision = snapshot.revision;
    let login = state
        .run_login(cookie, move |auth, previous| {
            let result = auth.login_oidc(&issuer, &subject, revision, &source, previous);
            if matches!(result, Err(AuthError::InvalidCredentials)) {
                auth.record_oidc_failure(&source)?;
            }
            result
        })
        .await;
    match login {
        Ok(created) => attach_session_cookie(
            redirect_found(&tx.return_to),
            &created,
            snapshot.values.access.public_origin.starts_with("https://"),
        ),
        Err(_) => redirect_found("/?auth_error=oidc_login_failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oidc_transaction_expiry_during_verification_is_not_an_identity_failure() {
        assert_eq!(
            verified_subject(Ok("owner".into()), 10, 9).unwrap(),
            "owner"
        );
        assert_eq!(
            verified_subject(Ok("owner".into()), 10, 10),
            Err(VerificationError::ExpiredTransaction)
        );
        assert_eq!(
            verified_subject(Err(TokenError::Invalid), 10, 11),
            Err(VerificationError::ExpiredTransaction)
        );
        assert_eq!(
            verified_subject(Err(TokenError::Unavailable), 10, 9),
            Err(VerificationError::Unavailable)
        );
    }
}
