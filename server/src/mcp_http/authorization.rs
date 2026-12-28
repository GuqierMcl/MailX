//! Authenticate once per HTTP request. Streams and batches retain only the
//! grant needed to observe expiry and revocation while the request is active.
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use http::{HeaderMap, StatusCode, header};
use serde_json::json;
use tokio::sync::broadcast;
use tokio::time::Instant;
use zeroize::Zeroizing;

use super::unauthorized_mcp;
use crate::auth::mcp_oauth::{
    MCP_OAUTH_ACCESS_TOKEN_PREFIX, McpResource, Revocation, VerifyMcpOAuthTokenOutcome,
    is_local_credential, scope_allows_tools,
};
use crate::auth::oidc::{TokenError, is_jwt};
use crate::auth::settings::InstanceSettings;
use crate::auth::{extract_session_cookie, sha256_hex};
use crate::instance_runtime::InstanceRuntime;
use crate::state::AppState;

const INTROSPECTION_INTERVAL: Duration = Duration::from_secs(10);

enum Source {
    Personal,
    Builtin {
        client: String,
        family: String,
    },
    Signed,
    Introspected {
        token: Zeroizing<String>,
        started: Instant,
    },
}

pub(super) struct McpGrant {
    pub token_id: String,
    source: Source,
    revision: u32,
    expires_at: Option<i64>,
    revoked: broadcast::Receiver<Revocation>,
    invalidated: bool,
}

impl McpGrant {
    pub(super) fn session_key(&self) -> String {
        format!("{}:{}", self.revision, self.token_id)
    }

    fn affected(&self, event: Revocation) -> bool {
        match (&self.source, event) {
            (Source::Personal, Revocation::Personal(id)) => self.token_id == id,
            (Source::Builtin { client, .. }, Revocation::Client(id)) => *client == id,
            (Source::Builtin { family, .. }, Revocation::Family(id)) => *family == id,
            _ => false,
        }
    }

    pub(super) fn valid(&mut self, state: &AppState) -> bool {
        if self.invalidated
            || self.revision != state.settings().mcp_revision
            || self
                .expires_at
                .is_some_and(|unix| unix <= Utc::now().timestamp())
        {
            return false;
        }
        loop {
            match self.revoked.try_recv() {
                Ok(change) => {
                    if self.affected(change) {
                        self.invalidated = true;
                        return false;
                    }
                }
                Err(broadcast::error::TryRecvError::Empty) => return true,
                Err(_) => {
                    self.invalidated = true;
                    return false;
                }
            }
        }
    }

    pub(super) async fn until_revoked(self, state: &Arc<AppState>) {
        // Opaque tokens already recheck the settings before each introspection.
        if matches!(self.source, Source::Introspected { .. })
            || !state.settings().values.remote_mcp.external()
        {
            return self.until_token_invalid(state).await;
        }
        let revision = self.revision;
        let reset = async {
            while state.settings().mcp_revision == revision {
                tokio::time::sleep(INTROSPECTION_INTERVAL).await;
                if state.refresh_after_reset().await.is_err() {
                    break;
                }
            }
        };
        tokio::select! {
            _ = reset => (),
            _ = self.until_token_invalid(state) => (),
        }
    }

    async fn until_token_invalid(mut self, state: &Arc<AppState>) {
        if let Source::Introspected { token, started } = &self.source {
            let mut last_request = *started;
            loop {
                let refresh = async {
                    // Count provider latency and time before the stream's first poll.
                    tokio::time::sleep_until(last_request + INTROSPECTION_INTERVAL).await;
                    state
                        .refresh_after_reset()
                        .await
                        .map_err(|_| TokenError::Unavailable)?;
                    let snapshot = state.settings();
                    if self.revision != snapshot.mcp_revision {
                        return Err(TokenError::Invalid);
                    }
                    last_request = Instant::now();
                    verify_external(&snapshot, token).await
                };
                tokio::select! {
                    _ = expiry(self.expires_at) => return,
                    result = refresh => {
                        let Ok(next) = result else { return };
                        self.expires_at = Some(self.expires_at.map_or(next, |old| old.min(next)));
                    }
                }
            }
        }
        let expiry = expiry(self.expires_at);
        let revoked = async {
            while let Ok(change) = self.revoked.recv().await {
                if self.affected(change) {
                    break;
                }
            }
        };
        tokio::select! { _ = expiry => (), _ = revoked => () }
    }
}

async fn expiry(timestamp: Option<i64>) {
    let Some(unix) = timestamp else {
        return std::future::pending().await;
    };
    let ms = unix
        .saturating_mul(1000)
        .saturating_sub(Utc::now().timestamp_millis());
    tokio::time::sleep(Duration::from_millis(ms.max(0) as u64)).await;
}

async fn verify_external(snapshot: &InstanceSettings, token: &str) -> Result<i64, TokenError> {
    let provider = snapshot.provider.as_ref().ok_or(TokenError::Invalid)?;
    let identity = snapshot.oidc.as_ref().ok_or(TokenError::Invalid)?;
    let credentials = snapshot
        .values
        .remote_mcp
        .introspection_id()
        .zip(snapshot.secrets.introspection.as_ref());
    let resource = snapshot.mcp_resource();
    tokio::time::timeout(
        Duration::from_secs(10),
        provider.verify_access(token, &identity.subject, &resource, credentials),
    )
    .await
    .map_err(|_| TokenError::Unavailable)?
}

async fn verify_bearer(
    state: &AppState,
    snapshot: &InstanceSettings,
    bearer: &str,
) -> Result<(String, Source, Option<i64>), TokenError> {
    if bearer.starts_with("mxmcp_") {
        let token = Zeroizing::new(bearer.to_owned());
        let (id, expires_at) = state
            .run_auth(move |auth| auth.verify_mcp_token(&token))
            .await
            .map_err(|_| TokenError::Unavailable)?
            .ok_or(TokenError::Invalid)?;
        return Ok((id, Source::Personal, expires_at));
    }
    if snapshot.values.remote_mcp.builtin() && bearer.starts_with(MCP_OAUTH_ACCESS_TOKEN_PREFIX) {
        let token = Zeroizing::new(bearer.to_owned());
        let resource = snapshot.mcp_resource();
        let revision = snapshot.mcp_revision;
        let result = state
            .run_auth(move |auth| {
                auth.verify_mcp_oauth_access_token(
                    &token,
                    McpResource {
                        uri: &resource,
                        revision,
                    },
                )
            })
            .await
            .map_err(|_| TokenError::Unavailable)?;
        let VerifyMcpOAuthTokenOutcome::Valid {
            token_id,
            client_id,
            family_id,
            expires_at,
            scope,
        } = result
        else {
            return Err(TokenError::Invalid);
        };
        if !scope_allows_tools(&scope) {
            return Err(TokenError::InsufficientScope);
        }
        return Ok((
            token_id,
            Source::Builtin {
                client: client_id,
                family: family_id,
            },
            Some(expires_at),
        ));
    }
    if !snapshot.values.remote_mcp.external() || is_local_credential(bearer) {
        return Err(TokenError::Invalid);
    }
    let started = Instant::now();
    let expires = verify_external(snapshot, bearer).await?;
    let source = if is_jwt(bearer) {
        Source::Signed
    } else {
        Source::Introspected {
            token: Zeroizing::new(bearer.to_owned()),
            started,
        }
    };
    Ok((sha256_hex(bearer), source, Some(expires)))
}

fn unavailable(code: &'static str, message: &'static str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"ok": false, "error": {"code": code, "message": message}})),
    )
        .into_response()
}

fn denial(state: &AppState, error: TokenError) -> Response {
    match error {
        TokenError::Invalid => unauthorized_mcp(state, Some("invalid_token"), "Invalid, expired, or revoked MCP token"),
        TokenError::InsufficientScope => (
            StatusCode::FORBIDDEN,
            [(header::WWW_AUTHENTICATE, r#"Bearer error="insufficient_scope", scope="mcp:tools""#), (header::CACHE_CONTROL, "no-store")],
            Json(json!({"ok":false,"error":{"code":"insufficient_scope","message":"Requires mcp:tools"}}))
        ).into_response(),
        TokenError::Unavailable => unavailable("unavailable", "Unable to verify the access token"),
    }
}

pub(super) async fn authenticate_mcp(
    state: &Arc<AppState>,
    snapshot: &InstanceSettings,
    headers: &HeaderMap,
) -> Result<(McpGrant, Arc<InstanceRuntime>), Response> {
    if !snapshot.values.remote_mcp.enabled()
        || snapshot.mcp_revision != state.settings().mcp_revision
    {
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    if extract_session_cookie(headers).is_some() {
        return Err(unauthorized_mcp(
            state,
            None,
            "Browser session cookies are rejected on /mcp",
        ));
    }
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let bearer = values
        .next()
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split_once(' '))
        .filter(|(kind, _)| kind.eq_ignore_ascii_case("bearer") && values.next().is_none())
        .map(|(_, token)| token.trim())
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 16384
                && s.bytes().all(|b| b.is_ascii_graphic() && b != b',')
        })
        .ok_or_else(|| {
            unauthorized_mcp(state, None, "Expected Authorization: Bearer <mcp_token>")
        })?;
    let revoked = state.subscribe_mcp_revocations();
    let (token_id, source, expires_at) = verify_bearer(state, snapshot, bearer)
        .await
        .map_err(|error| denial(state, error))?;
    // Discovery, signature verification or introspection may span a reset.
    if snapshot.values.remote_mcp.external() && state.refresh_after_reset().await.is_err() {
        return Err(denial(state, TokenError::Unavailable));
    }
    let mut grant = McpGrant {
        token_id,
        source,
        revision: snapshot.mcp_revision,
        expires_at,
        revoked,
        invalidated: false,
    };
    if !grant.valid(state) {
        return Err(denial(state, TokenError::Invalid));
    }
    let runtime = state.ready_runtime().ok_or_else(|| {
        unavailable(
            "coreNotReady",
            "MailX mail runtime is temporarily unavailable",
        )
    })?;
    if !runtime.mcp_enabled() {
        return Err((StatusCode::FORBIDDEN, Json(json!({"ok": false, "error": {"code": "mcpDisabled", "message":"MailX MCP tools are turned off"}}))).into_response());
    }
    Ok((grant, runtime))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn overdue_opaque_grant_rechecks_on_first_poll() {
        let dir = crate::test_support::instance_dir();
        let state = super::super::tests::test_state(dir.path(), true);
        let grant = McpGrant {
            token_id: "opaque".into(),
            source: Source::Introspected {
                token: Zeroizing::new("opaque".into()),
                started: Instant::now() - Duration::from_secs(10),
            },
            revision: state.settings().mcp_revision,
            expires_at: Some(Utc::now().timestamp() + 60),
            revoked: state.subscribe_mcp_revocations(),
            invalidated: false,
        };
        // The provider is absent, so revalidation immediately ends the stream.
        tokio::time::timeout(Duration::from_secs(1), grant.until_revoked(&state))
            .await
            .expect("initial verification time counts toward the first ten seconds");
    }
}
