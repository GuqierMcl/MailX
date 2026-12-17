//! Startup and daily cleanup of the local copies made by opening an attachment.
//!
//! The copies are plaintext files, including the decrypted attachments of an
//! OpenPGP message, so they are removed once they outlive the retention window
//! in the settings. A cleanup never blocks startup and never fails loudly: a
//! copy another program still holds open is skipped and retried on the next
//! pass.
use std::time::Duration;

use mailx_core::{AppError, CleanupReport, ErrorCode};
use tauri::{AppHandle, Manager};

use crate::state::DesktopState;

/// How often an open MailX checks for expired copies.
const CLEANUP_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// One pass with the stored settings. Automatic cleanup that the user turned off
/// removes nothing at all; the manual command in `commands.rs` is the only way
/// to clean up then, and it uses the same window.
pub(crate) async fn cleanup(state: &DesktopState) -> Result<CleanupReport, AppError> {
    let settings = state
        .settings(|store| store.get())
        .await?
        .settings
        .attachments;
    if !settings.auto_cleanup {
        return Ok(CleanupReport::default());
    }
    let store = state.attachment_store(crate::commands::attachment_root(
        state,
        settings.directory.as_deref(),
    )?)?;
    let days = settings.retention_days;
    tauri::async_runtime::spawn_blocking(move || store.cleanup(days, mailx_core::unix_now()))
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))
}

/// Checks once just after launch and then every 24 hours, off the UI thread.
pub(crate) fn schedule(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            if let Some(state) = app.try_state::<DesktopState>() {
                let _ = cleanup(&state).await;
            }
            tokio::time::sleep(CLEANUP_INTERVAL).await;
        }
    });
}
