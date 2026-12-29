//! HTTP operations scoped to the browser session, independent of mailbox startup.
use super::{api_ok, auth_err_response, extract_client_ip, require_authenticated_session_only};
use crate::{auth::LocalProof, state::AppState};
use axum::{
    Extension, Json,
    extract::{ConnectInfo, Path, State},
    response::Response,
};
use http::{HeaderMap, Method};
use serde::Deserialize;
use serde_json::json;
use std::{net::SocketAddr, sync::Arc};

type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

pub(super) async fn list(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::GET, &headers).await {
        Ok(s) => s,
        Err(e) => return *e,
    };
    match state
        .run_auth(move |auth| auth.active_sessions(&session))
        .await
    {
        Ok(items) => api_ok(json!({
            "sessions": items,
            "serverTime": chrono::Utc::now().timestamp(),
        })),
        Err(e) => auth_err_response(e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rename {
    label: String,
}

pub(super) async fn rename(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<Rename>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::PATCH, &headers).await {
        Ok(s) => s,
        Err(e) => return *e,
    };
    match state
        .run_auth(move |auth| auth.rename_session(&session, &id, &input.label))
        .await
    {
        Ok(()) => {
            if let Some(runtime) = state.ready_runtime() {
                runtime.emit_sse("web-session-changed", json!({}));
            }
            api_ok(json!({"saved":true}))
        }
        Err(e) => auth_err_response(e),
    }
}

pub(super) async fn revoke_one(
    State(state): State<Arc<AppState>>,
    peer: Peer,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(proof): Json<LocalProof>,
) -> Response {
    revoke(state, peer, headers, proof, Some(id)).await
}

pub(super) async fn revoke_others(
    State(state): State<Arc<AppState>>,
    peer: Peer,
    headers: HeaderMap,
    Json(proof): Json<LocalProof>,
) -> Response {
    revoke(state, peer, headers, proof, None).await
}

async fn revoke(
    state: Arc<AppState>,
    peer: Peer,
    headers: HeaderMap,
    proof: LocalProof,
    target: Option<String>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(session) => session,
        Err(resp) => return *resp,
    };
    let lifecycle = Arc::clone(&state.lifecycle);
    let client_ip = extract_client_ip(
        &headers,
        peer.map(|p| p.0.0),
        state.settings().access_for(&headers),
    );
    match state
        .run_auth(move |auth| {
            let revoked =
                auth.revoke_other_sessions(&session, &proof, &client_ip, target.as_deref())?;
            if !revoked.is_empty()
                && let Some(runtime) = lifecycle.ready()
            {
                runtime
                    .body_store
                    .revoke_sessions(|hash| revoked.contains(hash));
                runtime.emit_sse("web-session-changed", json!({}));
            }
            Ok(revoked.len())
        })
        .await
    {
        Ok(count) => api_ok(json!({"revokedCount": count})),
        Err(err) => auth_err_response(err),
    }
}

pub(super) async fn history(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Query(query): axum::extract::Query<crate::auth::history::HistoryQuery>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::GET, &headers).await {
        Ok(s) => s,
        Err(e) => return *e,
    };
    match state
        .run_auth(move |auth| auth.login_history(&session, query))
        .await
    {
        Ok(items) => api_ok(items),
        Err(e) => auth_err_response(e),
    }
}

#[derive(Deserialize)]
#[serde(try_from = "serde_json::Map<String, serde_json::Value>")]
pub(super) struct Claim;

// A derived empty struct also accepts an empty JSON array.
impl TryFrom<serde_json::Map<String, serde_json::Value>> for Claim {
    type Error = &'static str;

    fn try_from(input: serde_json::Map<String, serde_json::Value>) -> Result<Self, Self::Error> {
        if !input.is_empty() {
            return Err("expected an empty object");
        }
        Ok(Claim)
    }
}

pub(super) async fn claim(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(Claim): Json<Claim>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(s) => s,
        Err(e) => return *e,
    };
    match state
        .run_auth(move |auth| auth.claim_login_alert(&session))
        .await
    {
        Ok(result) => api_ok(result),
        Err(e) => auth_err_response(e),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Acknowledge {
    claim_id: String,
}

pub(super) async fn ack(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(input): Json<Acknowledge>,
) -> Response {
    let session = match require_authenticated_session_only(&state, &Method::POST, &headers).await {
        Ok(s) => s,
        Err(e) => return *e,
    };
    match state
        .run_auth(move |auth| auth.acknowledge_login_alert(&session, &input.claim_id))
        .await
    {
        Ok(acknowledged) => api_ok(json!({"acknowledged": acknowledged})),
        Err(e) => auth_err_response(e),
    }
}
