//! Keep a recovery entry while a silent launch, hidden window or released WebView is in the background.
use super::{ID, TrayState};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use tauri::{AppHandle, Manager};

#[derive(Default)]
pub(super) struct Status {
    background: AtomicBool,
    unread: AtomicI64,
}

pub(crate) fn foreground(app: &AppHandle) {
    if let Some(state) = app.try_state::<TrayState>() {
        state.mac.background.store(false, Ordering::Relaxed);
        set_accessory(false);
        if let Some(icon) = app.tray_by_id(ID) {
            let _ = icon.set_title(None::<&str>);
        }
    }
}
pub(crate) fn background(app: &AppHandle) {
    app.state::<TrayState>()
        .mac
        .background
        .store(true, Ordering::Relaxed);
    super::refresh(app);
}

fn set_accessory(hide: bool) {
    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        let policy = if hide {
            NSApplicationActivationPolicy::Accessory
        } else {
            NSApplicationActivationPolicy::Regular
        };
        if app.activationPolicy() != policy {
            app.setActivationPolicy(policy);
        }
    }
}

pub(super) fn apply(app: &AppHandle, status: &Status, visible: bool) {
    let Some(preference) = crate::lifecycle::hide_background_dock(app) else {
        return;
    };
    let hide = preference
        && visible
        && status.background.load(Ordering::Relaxed)
        && !app.webview_windows().values().any(|w| {
            w.label() != crate::window_chrome::MAIN_WINDOW && w.is_visible().unwrap_or(true)
        });
    set_accessory(hide);
    let count = status.unread.load(Ordering::Relaxed);
    if let Some(icon) = app.tray_by_id(ID) {
        let _ = icon.set_title((hide && count > 0).then(|| count.to_string()));
    }
}

pub(crate) fn unread(app: &AppHandle, count: Option<i64>) {
    if let Some(state) = app.try_state::<TrayState>() {
        state
            .mac
            .unread
            .store(count.unwrap_or(0), Ordering::Relaxed);
        super::refresh(app);
    }
}
