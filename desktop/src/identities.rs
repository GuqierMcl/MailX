//! Desktop IPC commands for an account's sending addresses (aliases),
//! docs/architecture/identities.md.
use mailx_core::{
    ApiResult, IdentitySmtpTarget, IdentitySuggestion, ProtocolVerification, SaveIdentityRequest,
    SaveIdentitySmtpRequest, SavePrimaryIdentityRequest, SenderIdentity, SetDefaultIdentityRequest,
    VerifyIdentitySmtp,
};
use serde::Deserialize;
use tauri::{AppHandle, Emitter, EventTarget, Manager, State, WebviewWindow};

use crate::commands::{authorize, parse, respond};
use crate::state::DesktopState;
use crate::window_access::{WindowKind, url_allowed};

/// Carries the full list after any change, so every window's composer and
/// account settings stay in step.
pub(crate) const IDENTITIES_EVENT: &str = "mailx://identities-changed";

fn emit_identities_changed(app: &AppHandle, identities: &[SenderIdentity]) {
    for (label, window) in app.webview_windows() {
        if WindowKind::parse(&label).is_some() && window.url().is_ok_and(|url| url_allowed(&url)) {
            let _ = app.emit_to(
                EventTarget::webview_window(label),
                IDENTITIES_EVENT,
                identities.to_vec(),
            );
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestArgs<T> {
    request: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DismissArgs {
    account_id: String,
    address: String,
}

#[tauri::command]
pub(crate) async fn identities_suggestions(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
) -> Result<ApiResult<Vec<IdentitySuggestion>>, ()> {
    let result = match authorize(&window, "identities_suggestions") {
        Ok(_) => state.run(|core| core.identities_suggestions()).await,
        Err(error) => Err(error),
    };
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn identities_dismiss_suggestion(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<IdentitySuggestion>>, ()> {
    let parsed = authorize(&window, "identities_dismiss_suggestion")
        .and_then(|_| parse::<DismissArgs>(request.body()));
    let result = match parsed {
        Ok(args) => {
            state
                .run(move |core| {
                    core.identities_dismiss_suggestion(&args.account_id, &args.address)
                })
                .await
        }
        Err(error) => Err(error),
    };
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn identities_list(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
) -> Result<ApiResult<Vec<SenderIdentity>>, ()> {
    let result = match authorize(&window, "identities_list") {
        Ok(_) => state.run(|core| core.identities_list()).await,
        Err(error) => Err(error),
    };
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn identities_save(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<SenderIdentity>>, ()> {
    let parsed = authorize(&window, "identities_save")
        .and_then(|_| parse::<RequestArgs<SaveIdentityRequest>>(request.body()));
    let result = match parsed {
        Ok(args) => {
            state
                .run(move |core| core.identity_save(args.request))
                .await
        }
        Err(error) => Err(error),
    };
    if let Ok(updated) = &result {
        emit_identities_changed(&app, updated);
    }
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn identities_save_smtp(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<SenderIdentity>>, ()> {
    let parsed = authorize(&window, "identities_save_smtp")
        .and_then(|_| parse::<RequestArgs<SaveIdentitySmtpRequest>>(request.body()));
    let result = match parsed {
        Ok(args) => {
            state
                .run(move |core| core.identity_save_smtp(args.request))
                .await
        }
        Err(error) => Err(error),
    };
    if let Ok(updated) = &result {
        emit_identities_changed(&app, updated);
    }
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn identities_remove_smtp(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<SenderIdentity>>, ()> {
    let parsed = authorize(&window, "identities_remove_smtp")
        .and_then(|_| parse::<RequestArgs<IdentitySmtpTarget>>(request.body()));
    let result = match parsed {
        Ok(args) => {
            state
                .run(move |core| core.identity_remove_smtp(args.request))
                .await
        }
        Err(error) => Err(error),
    };
    if let Ok(updated) = &result {
        emit_identities_changed(&app, updated);
    }
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn identities_verify_smtp(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<ProtocolVerification>, ()> {
    let parsed = authorize(&window, "identities_verify_smtp")
        .and_then(|_| parse::<RequestArgs<VerifyIdentitySmtp>>(request.body()));
    Ok(respond(match parsed {
        Ok(args) => match state.core() {
            Ok(core) => Box::pin(core.verify_identity_smtp(args.request)).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn identities_save_primary(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<SenderIdentity>>, ()> {
    let parsed = authorize(&window, "identities_save_primary")
        .and_then(|_| parse::<RequestArgs<SavePrimaryIdentityRequest>>(request.body()));
    let result = match parsed {
        Ok(args) => {
            state
                .run(move |core| core.identity_save_primary(args.request))
                .await
        }
        Err(error) => Err(error),
    };
    if let Ok(updated) = &result {
        emit_identities_changed(&app, updated);
    }
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn identities_delete(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<SenderIdentity>>, ()> {
    let parsed =
        authorize(&window, "identities_delete").and_then(|_| parse::<IdArgs>(request.body()));
    let result = match parsed {
        Ok(args) => state.run(move |core| core.identity_delete(&args.id)).await,
        Err(error) => Err(error),
    };
    if let Ok(updated) = &result {
        emit_identities_changed(&app, updated);
    }
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn identities_set_default(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<SenderIdentity>>, ()> {
    let parsed = authorize(&window, "identities_set_default")
        .and_then(|_| parse::<RequestArgs<SetDefaultIdentityRequest>>(request.body()));
    let result = match parsed {
        Ok(args) => {
            state
                .run(move |core| core.identity_set_default(args.request))
                .await
        }
        Err(error) => Err(error),
    };
    if let Ok(updated) = &result {
        emit_identities_changed(&app, updated);
    }
    Ok(respond(result))
}
