use super::AppState;
use crate::auth::{
    AuthError, ValidatedSession,
    notifications::{Action, TargetRef},
};
use http::HeaderMap;
use serde_json::{Value, json};
use std::net::SocketAddr;

pub(super) async fn dispatch(
    state: &AppState,
    session: ValidatedSession,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    command: &str,
    payload: Value,
) -> Result<Value, AuthError> {
    let invalid = || AuthError::InvalidSetting("request");
    let runtime = state.ready_runtime();
    if command == "instance_list_notification_targets" && payload == json!({}) {
        let mut targets = state
            .run_auth(move |auth| auth.notification_targets(&session))
            .await?;
        if let Some(runtime) = &runtime {
            runtime.notifications.include_status(&mut targets);
        }
        return Ok(json!({"targets":targets,"available":runtime.is_some()}));
    }
    let ip = super::super::extract_client_ip(headers, peer, state.settings().access_for(headers));
    let core = runtime.as_ref().map(|runtime| runtime.core.clone());
    if command == "instance_save_notification_target" {
        let request = serde_json::from_value(payload).map_err(|_| invalid())?;
        let core = core.ok_or(AuthError::SessionUnavailable)?;
        return state
            .run_auth(move |auth| auth.save_notification_target(&session, &ip, &core, request))
            .await;
    }
    let action = match command {
        "instance_enable_notification_target" => Action::Enable,
        "instance_disable_notification_target" => Action::Disable,
        "instance_delete_notification_target" => Action::Delete,
        "instance_reconfirm_notification_target" => Action::Reconfirm,
        "instance_test_notification_target" => Action::Test,
        _ => return Err(invalid()),
    };
    if !matches!(action, Action::Delete | Action::Disable) && core.is_none() {
        return Err(AuthError::SessionUnavailable);
    }
    let target: TargetRef = serde_json::from_value(payload).map_err(|_| invalid())?;
    let test_session = session.clone();
    let id = target.id.clone();
    let revision = target.revision;
    let result = state
        .run_auth(move |auth| {
            auth.change_notification_target(&session, &ip, core.as_ref(), action, &target)
        })
        .await?;
    if action == Action::Test {
        let runtime = runtime.ok_or(AuthError::SessionUnavailable)?;
        let result = runtime.notifications.test(id, revision, test_session).await;
        return Ok(json!({"result":result}));
    }
    Ok(result)
}
