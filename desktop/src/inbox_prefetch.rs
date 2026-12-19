use mailx_core::MailxCore;
use tauri::{AppHandle, Emitter, EventTarget};

use crate::window_chrome::MAIN_WINDOW;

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
