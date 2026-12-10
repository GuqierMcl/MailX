//! Desktop IPC commands for an account's sending addresses (aliases),
//! docs/architecture/identities.md.
use mailx_core::SenderIdentity;
use tauri::{AppHandle, Emitter, EventTarget, Manager};

use crate::rpc_bridge::desktop_rpc_commands;
use crate::window_access::{WindowKind, url_allowed};

/// Carries the full list after any change, so every window's composer and
/// account settings stay in step.
pub(crate) const IDENTITIES_EVENT: &str = "mailx://identities-changed";

pub(crate) fn emit_identities_changed(app: &AppHandle, identities: &[SenderIdentity]) {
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

desktop_rpc_commands!(
    identities_suggestions,
    identities_dismiss_suggestion,
    identities_list,
    identities_save,
    identities_save_smtp,
    identities_remove_smtp,
    identities_verify_smtp,
    identities_save_primary,
    identities_delete,
    identities_set_default,
);
