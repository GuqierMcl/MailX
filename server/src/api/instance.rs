//! Protected host commands that remain available when the mail core is offline.

use axum::response::Response;
use http::HeaderMap;
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;

use super::{AppState, AuthError, ValidatedSession, api_ok, auth_err_response};
use crate::auth::settings::{Edit, InstanceSettings};
use crate::config::MasterKeySource;

mod notifications;
mod web_push;

pub(super) async fn settings(
    state: &Arc<AppState>,
    session: ValidatedSession,
    headers: HeaderMap,
    peer: Option<SocketAddr>,
    command: &str,
    mut payload: Value,
) -> Response {
    if command.ends_with("_web_push")
        || matches!(
            command,
            "instance_set_web_push_verification_mode"
                | "instance_reduce_web_push_verification_mode"
                | "instance_ack_web_push_focus"
                | "instance_claim_web_notice"
                | "instance_resolve_web_push_click"
                | "instance_prepare_web_push_copy"
                | "instance_complete_web_push_copy"
        )
    {
        return web_push::dispatch(state, session, &headers, peer, command, payload)
            .await
            .map(api_ok)
            .unwrap_or_else(auth_err_response);
    }
    if command.ends_with("_notification_target") || command == "instance_list_notification_targets"
    {
        return notifications::dispatch(state, session, &headers, peer, command, payload)
            .await
            .map(api_ok)
            .unwrap_or_else(auth_err_response);
    }
    let Some(args) = payload.as_object_mut() else {
        return auth_err_response(AuthError::Validation("Expected an object.".into()));
    };
    if command == "instance_get_settings" {
        if !args.is_empty() {
            return auth_err_response(AuthError::Validation("Expected an empty object.".into()));
        }
        return api_ok(settings_view(
            state,
            &state.settings(),
            &headers,
            peer,
            &session,
        ));
    }
    let Some(revision) = args
        .remove("revision")
        .and_then(|n| n.as_u64()?.try_into().ok())
    else {
        return auth_err_response(AuthError::InvalidSetting("revision"));
    };
    if command == "instance_begin_oidc" {
        return super::oidc::begin_binding(state, session, &headers, peer, revision, payload)
            .await
            .unwrap_or_else(auth_err_response);
    }
    let edit = match parse_edit(command, payload) {
        Ok(edit) => edit,
        Err(e) => return auth_err_response(e),
    };
    let app = Arc::clone(state);
    let result = state
        .run_auth(move |auth| {
            let snapshot = auth.update_settings(&app, &session, &headers, peer, revision, edit)?;
            Ok(settings_view(&app, &snapshot, &headers, peer, &session))
        })
        .await;
    match result {
        Ok(view) => api_ok(view),
        Err(error) => auth_err_response(error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessRequest {
    access: crate::access::Access,
}

fn parse_edit(command: &str, mut payload: Value) -> Result<Edit, AuthError> {
    let invalid = AuthError::InvalidSetting;
    let args = payload.as_object().ok_or(invalid("request"))?;
    match command {
        "instance_update_settings" if args.len() == 1 => payload["updateCheckEnabled"]
            .as_bool()
            .map(Edit::VersionCheck)
            .ok_or(invalid("updateCheckEnabled")),
        "instance_update_mcp" if args.len() == 1 => {
            let mut remote = payload["remoteMcp"].take();
            let secret = remote
                .as_object_mut()
                .ok_or(invalid("remoteMcp"))?
                .remove("introspectionSecret")
                .map(serde_json::from_value)
                .transpose()
                .map_err(|_| invalid("introspectionSecret"))?;
            let policy = serde_json::from_value(remote).map_err(|_| invalid("remoteMcp"))?;
            Ok(Edit::RemoteMcp(policy, secret))
        }
        "instance_update_network" => serde_json::from_value(payload)
            .map(Edit::Network)
            .map_err(|_| invalid("allowedPrivateHosts")),
        "instance_begin_access" if payload["access"].is_object() => {
            let input = &payload["access"];
            if !input["publicOrigin"].is_string() {
                return Err(invalid("publicOrigin"));
            }
            if !input["additionalOrigins"]
                .as_array()
                .is_some_and(|list| list.iter().all(Value::is_string))
            {
                return Err(invalid("additionalOrigins"));
            }
            serde_json::from_value::<AccessRequest>(payload)
                .map(|request| Edit::BeginAccess(request.access))
                .map_err(|_| invalid("trustedProxies"))
        }
        "instance_confirm_oidc" | "instance_cancel_oidc" if args.len() == 1 => {
            let id = payload["id"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .ok_or(invalid("oidcBinding"))?;
            Ok(if command == "instance_confirm_oidc" {
                Edit::ConfirmOidc(id)
            } else {
                Edit::CancelOidc(id)
            })
        }
        "instance_unbind_oidc" if args.len() == 1 => {
            serde_json::from_value(payload["proof"].clone())
                .map(Edit::UnbindOidc)
                .map_err(|_| invalid("oidcBinding"))
        }
        "instance_confirm_access" | "instance_cancel_access" if args.len() == 1 => {
            let id = payload["id"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .ok_or(invalid("access"))?;
            Ok(if command == "instance_confirm_access" {
                Edit::ConfirmAccess(id)
            } else {
                Edit::CancelAccess(id)
            })
        }
        _ => Err(invalid("request")),
    }
}

fn settings_view(
    state: &AppState,
    snapshot: &InstanceSettings,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    session: &ValidatedSession,
) -> Value {
    let config = &state.config;
    let pending = snapshot.pending_access().map(|p| {
        json!({
            "id": p.id,
            "access": p.access,
            "confirmationOrigin": p.confirmation_origin,
            "expiresAt": p.expires_at,
            "remainingMs": p.remaining_ms(),
            "canConfirm": p.can_confirm(headers, peer, session),
        })
    });
    let oidc = snapshot.oidc.as_ref().map(|binding| {
        json!({
            "issuer": binding.client.issuer, "subject": binding.subject,
            "clientId": binding.client.client_id, "providerName": binding.client.provider_name,
            "scopes": binding.client.scopes, "clientSecretSet": snapshot.secrets.oidc.is_some(),
            "verified": binding.verified,
        })
    });
    let pending_oidc = snapshot.binding_for(session).and_then(|candidate| {
        let subject = candidate.subject.get()?;
        let provider = &candidate.provider;
        Some(json!({
            "id": candidate.id, "issuer": provider.client.issuer, "subject": subject,
            "clientId": provider.client.client_id, "providerName": provider.client.provider_name,
            "scopes": provider.client.scopes, "clientSecretSet": provider.has_client_secret(),
            "remainingMs": candidate.remaining_ms(),
        }))
    });
    // Explicit allowlist: exclude host paths, credential material and internal diagnostics.
    json!({
        "revision": snapshot.revision,
        "updateCheckEnabled": snapshot.values.update_check_enabled,
        "version": env!("CARGO_PKG_VERSION"),
        "externalMasterKey": matches!(config.master_key, MasterKeySource::External(_)),
        "bodyOrigin": config.body_origin,
        "startup": state.startup_status(),
        "oidcCallbackUrl": crate::auth::binding::callback_url(&snapshot.values.access),
        "oidc": oidc,
        "pendingOidc": pending_oidc,
        "remoteMcp": snapshot.values.remote_mcp,
        "access": snapshot.values.access,
        "pendingAccess": pending,
        "allowPrivateOutbound": snapshot.values.network.allow_private_outbound,
        "allowedPrivateHosts": snapshot.values.network.allowed_private_hosts,
        "allowCustomProxies": snapshot.values.network.allow_custom_proxies,
    })
}
