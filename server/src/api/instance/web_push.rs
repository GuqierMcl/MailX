use super::AppState;
use crate::access::browser_origin;
use crate::auth::{AuthError, ValidatedSession};
use crate::notifications::CopyPreparation;
use http::HeaderMap;
use serde_json::{Value, json};
use std::net::SocketAddr;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CompleteCopy {
    display_id: uuid::Uuid,
    recognition_id: uuid::Uuid,
}

pub(super) async fn dispatch(
    state: &AppState,
    session: ValidatedSession,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    command: &str,
    payload: Value,
) -> Result<Value, AuthError> {
    let invalid = || AuthError::InvalidSetting("request");
    let origin = browser_origin(headers).ok_or(AuthError::CsrfInvalid)?;
    let args = payload.as_object().ok_or_else(invalid)?;
    let ip = super::super::extract_client_ip(headers, peer, state.settings().access_for(headers));
    match command {
        "instance_get_web_push" if args.is_empty() => {
            let mut view = state
                .run_auth(move |auth| auth.get_web_push(&session, &origin))
                .await?;
            view["available"] = json!(state.ready_runtime().is_some());
            Ok(view)
        }
        "instance_prepare_web_push" if args.is_empty() => {
            state
                .run_auth(move |auth| auth.prepare_web_push(&session, &origin))
                .await
        }
        "instance_register_web_push" => {
            let request = serde_json::from_value(payload).map_err(|_| invalid())?;
            let runtime = state.ready_runtime().ok_or(AuthError::SessionUnavailable)?;
            state
                .run_auth(move |auth| {
                    auth.register_web_push(
                        &session,
                        &origin,
                        &ip,
                        &runtime.core,
                        &runtime.settings,
                        request,
                    )
                })
                .await
        }
        "instance_set_web_push_verification_mode"
        | "instance_reduce_web_push_verification_mode" => {
            let change = serde_json::from_value(payload).map_err(|_| invalid())?;
            let runtime = state.ready_runtime().ok_or(AuthError::SessionUnavailable)?;
            let remote = command == "instance_reduce_web_push_verification_mode";
            state
                .run_auth(move |auth| {
                    auth.change_push_mode(&session, &origin, &ip, &runtime, change, remote)
                })
                .await
        }
        "instance_test_web_push" => {
            let target = serde_json::from_value(payload).map_err(|_| invalid())?;
            let runtime = state.ready_runtime().ok_or(AuthError::SessionUnavailable)?;
            let test_session = session.clone();
            let grant = state
                .run_auth(move |auth| auth.test_web_push(&session, &origin, &ip, &target))
                .await?;
            let result = runtime.notifications.test_push(grant, test_session).await;
            Ok(json!({"result":result}))
        }
        "instance_revoke_web_push" if !args.contains_key("proof") => {
            let target = serde_json::from_value(payload).map_err(|_| invalid())?;
            state
                .run_auth(move |auth| auth.revoke_web_push(&session, &target))
                .await
        }
        "instance_complete_web_push_copy" => {
            let CompleteCopy {
                display_id,
                recognition_id,
            } = serde_json::from_value(payload).map_err(|_| invalid())?;
            let runtime = state.ready_runtime().ok_or(AuthError::SessionUnavailable)?;
            let service = runtime.notifications.clone();
            let core = runtime.core.clone();
            let email_id = state
                .run_auth(move |auth| {
                    service
                        .consume_copy(auth, &core, display_id, &session, &origin, recognition_id)
                        .ok_or(AuthError::RevisionConflict)
                })
                .await?;
            super::super::rpc::complete_verification_copy(
                &runtime,
                email_id,
                recognition_id.to_string(),
            )
            .await
            .map_err(|error| match error.code {
                mailx_core::ErrorCode::Conflict | mailx_core::ErrorCode::NotFound => {
                    AuthError::RevisionConflict
                }
                _ => AuthError::Internal("Cannot complete notification copy".into()),
            })
        }
        "instance_ack_web_push_focus"
        | "instance_claim_web_notice"
        | "instance_resolve_web_push_click"
        | "instance_prepare_web_push_copy"
            if args.len() == 1 =>
        {
            let id = args
                .get("displayId")
                .and_then(Value::as_str)
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
                .ok_or_else(invalid)?;
            let runtime = state.ready_runtime().ok_or(AuthError::SessionUnavailable)?;
            let service = runtime.notifications.clone();
            match command {
                "instance_ack_web_push_focus" => {
                    state
                        .run_auth(move |auth| {
                            Ok(json!({"accepted":service.focus(auth,id,&session,&origin)}))
                        })
                        .await
                }
                "instance_prepare_web_push_copy" => {
                    state
                        .run_auth(move |auth| {
                            Ok(match service.prepare_copy(auth, &runtime.core, id, &session, &origin) {
                                Some(CopyPreparation::Ready {email, recognition}) => json!({"emailId":email,"recognitionId":recognition}),
                                Some(CopyPreparation::Pending {expires_at}) => json!({"emailId":null,"recognitionId":null,"pending":true,"expiresAt":expires_at}),
                                None => json!({"emailId":null,"recognitionId":null}),
                            })
                        })
                        .await
                }
                "instance_claim_web_notice" => {
                    service.wait_for_focus(id, &session, &origin).await;
                    state
                        .run_auth(move |auth| {
                            let count = service.claim(auth, &runtime.core, id, &session, &origin);
                            Ok(json!({"count":count}))
                        })
                        .await
                }
                _ => {
                    state
                        .run_auth(move |auth| {
                            Ok(
                                match service.click(auth, &runtime.core, id, &session, &origin) {
                                    Some((account, email)) => {
                                        json!({"emailId":email,"accountId":account})
                                    }
                                    None => json!({"emailId":null,"accountId":null}),
                                },
                            )
                        })
                        .await
                }
            }
        }
        _ => Err(invalid()),
    }
}
