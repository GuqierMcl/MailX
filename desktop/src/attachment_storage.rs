//! Periodic cleanup of temporary local attachment copies created when opening
//! an attachment with the system default program.
//!
//! Regular copies expire after `REGULAR_RETENTION_DAYS` (30 days); decrypted
//! OpenPGP copies are plaintext and expire after `DECRYPTED_RETENTION_DAYS`
//! (1 day / 24 hours). Cleanup runs off the UI thread and never blocks startup
//! or surfaces noisy errors.
use std::time::Duration;

use mailx_core::{DECRYPTED_RETENTION_DAYS, REGULAR_RETENTION_DAYS};
use tauri::{AppHandle, Manager};

use crate::state::DesktopState;

const CLEANUP_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Checks once shortly after startup and then every hour so expired copies
/// (especially 24-hour decrypted plaintext copies) are cleaned promptly.
pub(crate) fn schedule(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            if let Some(state) = app.try_state::<DesktopState>()
                && let Ok(store) = state.attachment_store()
            {
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    store.cleanup(
                        REGULAR_RETENTION_DAYS,
                        DECRYPTED_RETENTION_DAYS,
                        mailx_core::unix_now(),
                    )
                })
                .await;
            }
            tokio::time::sleep(CLEANUP_INTERVAL).await;
        }
    });
}
