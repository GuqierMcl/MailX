//! Current-user default email application (`mailto:`) registration and status.
//!
//! Only the trusted main window can query or change it; the OS default-app
//! state is the source of truth, independent of the mail database. Development
//! builds and `MAILX_DATA_DIR`-isolated profiles never modify OS registrations.

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use mailx_core::{ApiResult, AppError, ErrorCode};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::commands::{authorize, parse, respond};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    pub is_default: bool,
    pub available: bool,
    /// True on platforms (Windows) where setting the default opens OS Settings
    /// for user confirmation rather than completing directly in-process.
    pub opens_system_settings: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyArgs {}

pub(super) fn failure() -> AppError {
    AppError {
        code: ErrorCode::StorageUnavailable,
        message: String::new(),
        field: Some("defaultMail".into()),
        affected_count: None,
    }
}

fn disabled_profile() -> bool {
    cfg!(debug_assertions)
        || crate::storage_location::PORTABLE_BUILD
        || std::env::var_os("MAILX_DATA_DIR").is_some()
}

fn unavailable_snapshot() -> Snapshot {
    Snapshot {
        is_default: false,
        available: false,
        opens_system_settings: cfg!(windows),
    }
}

/// Repairs a stale Windows `HKCU` `MailX.mailto` command path on packaged
/// startup (only if the key already exists and points elsewhere).
#[cfg(windows)]
pub(crate) fn repair_stale_registration_in_background() {
    if disabled_profile() {
        return;
    }
    tauri::async_runtime::spawn_blocking(windows::repair_stale_registration_if_present);
}

/// Brings the user-level AppImage `mailto:` entry and its icon up to date on
/// packaged startup (only if the user already created it for this AppImage).
#[cfg(target_os = "linux")]
pub(crate) fn refresh_appimage_entry_in_background(app: &AppHandle) {
    if disabled_profile() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || linux::refresh_appimage_entry_if_present(&app));
}

#[tauri::command]
pub(crate) async fn default_mail_get(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Snapshot>, ()> {
    let args =
        authorize(&window, "default_mail_get").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Err(error) => Err(error),
        Ok(_) => get_snapshot(window.app_handle().clone()).await,
    }))
}

#[tauri::command]
pub(crate) async fn default_mail_set(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Snapshot>, ()> {
    let args =
        authorize(&window, "default_mail_set").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Err(error) => Err(error),
        Ok(_) => set_default(window.app_handle().clone()).await,
    }))
}

async fn get_snapshot(app: AppHandle) -> Result<Snapshot, AppError> {
    if disabled_profile() {
        return Ok(unavailable_snapshot());
    }
    #[cfg(target_os = "windows")]
    {
        let _ = app;
        tauri::async_runtime::spawn_blocking(windows::get_snapshot)
            .await
            .map_err(|_| failure())?
    }
    #[cfg(target_os = "macos")]
    {
        macos::get_snapshot(app).await
    }
    #[cfg(target_os = "linux")]
    {
        tauri::async_runtime::spawn_blocking(move || linux::get_snapshot(&app))
            .await
            .map_err(|_| failure())?
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = app;
        Ok(unavailable_snapshot())
    }
}

async fn set_default(app: AppHandle) -> Result<Snapshot, AppError> {
    if disabled_profile() {
        return Err(AppError::new(ErrorCode::Unsupported));
    }
    #[cfg(target_os = "windows")]
    {
        tauri::async_runtime::spawn_blocking(move || windows::set_default(&app))
            .await
            .map_err(|_| failure())?
    }
    #[cfg(target_os = "macos")]
    {
        macos::set_default(app).await
    }
    #[cfg(target_os = "linux")]
    {
        tauri::async_runtime::spawn_blocking(move || linux::set_default(&app))
            .await
            .map_err(|_| failure())?
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = app;
        Err(AppError::new(ErrorCode::Unsupported))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_mail_commands_reject_extra_fields() {
        assert!(serde_json::from_value::<EmptyArgs>(serde_json::json!({})).is_ok());
        assert!(
            serde_json::from_value::<EmptyArgs>(serde_json::json!({"path": "/tmp/evil"})).is_err()
        );
    }

    #[test]
    fn unavailable_snapshot_marks_only_windows_as_opening_system_settings() {
        let snapshot = unavailable_snapshot();
        assert!(!snapshot.is_default);
        assert!(!snapshot.available);
        assert_eq!(snapshot.opens_system_settings, cfg!(windows));
    }
}
