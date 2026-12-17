use mailx_core::{AccountSyncState, MailxCore, SyncPhase};
use tauri::{AppHandle, Emitter, EventTarget, Manager};

use crate::{state::DesktopState, window_chrome::MAIN_WINDOW};

pub(crate) fn after_sync(app: &AppHandle, sync: &AccountSyncState) {
    if sync.phase == SyncPhase::Idle
        && sync.last_synced_at.is_some()
        && let Some(state) = app.try_state::<DesktopState>()
        && let Ok(core) = state.core()
    {
        request(app, &core, sync.account_id.clone());
    }
}

pub(crate) fn start_synced_accounts(app: &AppHandle, core: &MailxCore) {
    for sync in core.sync_states() {
        if sync.phase == SyncPhase::Idle && sync.last_synced_at.is_some() {
            request(app, core, sync.account_id);
        }
    }
}

fn request(app: &AppHandle, core: &MailxCore, account_id: String) {
    let app = app.clone();
    core.request_inbox_prefetch(account_id, move |ids| {
        let _ = app.emit_to(
            EventTarget::webview_window(MAIN_WINDOW),
            "mailx://inbox-bodies-cached",
            ids,
        );
    });
}

pub(crate) fn after_read(app: &AppHandle, core: &MailxCore, email_id: String) {
    let app = app.clone();
    core.request_neighbor_prefetch(email_id, move |ids| {
        let _ = app.emit_to(
            EventTarget::webview_window(MAIN_WINDOW),
            "mailx://inbox-bodies-cached",
            ids,
        );
    });
}
