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
        if MainThreadMarker::new().is_some() {
            if let Some((_, show_unread_count)) = crate::lifecycle::macos_tray_preferences(app) {
                let visible = crate::lifecycle::tray_options(app).1;
                let count = state.mac.unread.load(Ordering::Relaxed);
                if let Some(icon) = app.tray_by_id(ID) {
                    let _ = icon.set_title(unread_title(visible, false, show_unread_count, count));
                }
            }
        } else {
            super::refresh(app);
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

fn unread_title(
    visible: bool,
    hide_dock: bool,
    show_unread_count: bool,
    count: i64,
) -> Option<String> {
    (visible && count > 0 && (show_unread_count || hide_dock)).then(|| count.to_string())
}

pub(super) fn apply(app: &AppHandle, status: &Status, visible: bool) {
    if crate::compose::is_quitting(app) || crate::compose::is_exiting(app) {
        return;
    }
    let Some((hide_preference, show_unread_count)) = crate::lifecycle::macos_tray_preferences(app)
    else {
        return;
    };
    let hide = hide_preference
        && visible
        && status.background.load(Ordering::Relaxed)
        && !app.webview_windows().values().any(|w| {
            w.label() != crate::window_chrome::MAIN_WINDOW && w.is_visible().unwrap_or(true)
        });
    set_accessory(hide);
    let count = status.unread.load(Ordering::Relaxed);
    if let Some(icon) = app.tray_by_id(ID) {
        let _ = icon.set_title(unread_title(visible, hide, show_unread_count, count));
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

#[cfg(test)]
mod tests {
    use super::unread_title;

    #[test]
    fn shows_unread_title_when_enabled_or_dock_hidden() {
        assert_eq!(unread_title(true, false, true, 5).as_deref(), Some("5"));
        assert_eq!(unread_title(true, true, false, 5).as_deref(), Some("5"));
        assert_eq!(unread_title(true, true, true, 12).as_deref(), Some("12"));
    }

    #[test]
    fn hides_unread_title_when_icon_hidden_zero_or_both_options_off() {
        assert_eq!(unread_title(false, false, true, 5), None);
        assert_eq!(unread_title(false, true, true, 5), None);
        assert_eq!(unread_title(true, false, true, 0), None);
        assert_eq!(unread_title(true, true, false, 0), None);
        assert_eq!(unread_title(true, false, false, 5), None);
    }
}
