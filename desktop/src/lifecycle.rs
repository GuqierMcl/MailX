//! Main-window close policy. Window visibility never owns the Rust mail workers.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use mailx_core::diagnostics::{DiagnosticEvent, WindowReleaseStage};
use mailx_core::{
    ApiResult, AppError, CloseBehavior, ErrorCode, SettingsSnapshot, SupportedLocale,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, EventTarget, Manager, State, WebviewWindow};

use crate::commands::{authorize, parse, respond};
use crate::state::DesktopState;
use crate::window_chrome::{self, MAIN_WINDOW, Platform};

const EVENT: &str = "mailx://lifecycle";
const DESKTOP_ACTION_EVENT: &str = "mailx://desktop-action";
const MAX_PENDING_MAILTO: usize = 8;

/// How long after the main window exists its page may take to make its first
/// call. Past this a page that still has not is treated as blank: no close
/// prompt can be answered, so the window is closed directly.
const PAGE_BOOT_GRACE: Duration = Duration::from_secs(5);

pub(crate) struct LifecycleState(Mutex<Inner>);

struct Inner {
    policy: CloseBehavior,
    release_ui_in_background: bool,
    settings_revision: u64,
    locale: SupportedLocale,
    show_menu_bar_icon: bool,
    #[cfg(target_os = "macos")]
    macos_tray_prefs: Option<(bool, bool)>,
    background_available: bool,
    background_checked: bool,
    desktop_ready: bool,
    main_ready: bool,
    /// When the main window was created. A page that has not called back this
    /// long after it exists is blank, not booting.
    main_created_at: Option<Instant>,
    pending: Option<u64>,
    resolving: bool,
    /// Generation waiting for the main window to flush inline drafts before
    /// destroying the WebView to enter background.
    releasing: Option<u64>,
    /// Generation already confirmed by the page and waiting out `CLOSE_SETTLE`.
    release_confirmed: Option<u64>,
    /// True while the main window has been intentionally destroyed (or skipped
    /// on a silent login start) so only the Rust core stays resident.
    main_released: bool,
    /// An open arrived after destroy was queued but before its Destroyed event.
    reopen_after_destroy: bool,
    /// True during a login launch while startup preferences are still loading
    /// before deciding whether to create the main window.
    login_deferred: bool,
    /// One-shot guard set right before destroying the last window on purpose so
    /// Tauri's `ExitRequested { code: None }` does not quit the background core.
    expect_empty_exit: bool,
    pending_desktop_action: Option<serde_json::Value>,
    pending_mailto: std::collections::VecDeque<String>,
    pending_open_request: Option<crate::notifications::OpenRequest>,
    generation: u64,
    revision: u64,
    quit_timed_out: bool,
    recovery_pending: bool,
    /// Some((silent, release_ui)) waits for the first tray-host probe before
    /// deciding whether to leave a login-launched app without a visible window.
    startup_silent: Option<(bool, bool)>,
}

impl Inner {
    fn can_release(&self, generation: u64) -> bool {
        self.releasing == Some(generation) && self.background_available && !self.main_released
    }

    fn clear_releasing(&mut self) -> Option<u64> {
        self.release_confirmed = None;
        self.releasing.take()
    }

    fn confirm_release(&mut self, generation: u64) -> bool {
        if !self.can_release(generation) || self.release_confirmed == Some(generation) {
            return false;
        }
        self.release_confirmed = Some(generation);
        true
    }

    fn update_background(&mut self, available: bool, checked: bool) -> Option<u64> {
        let lost = self.background_available && !available;
        if lost {
            self.recovery_pending = true;
        } else if available {
            self.recovery_pending = false;
        }
        self.background_available = available;
        self.background_checked = checked;
        if lost { self.clear_releasing() } else { None }
    }
}

fn record_release(app: &AppHandle, generation: u64, stage: WindowReleaseStage) {
    crate::diagnostics::record(app, DiagnosticEvent::WindowRelease { generation, stage });
}

impl Default for LifecycleState {
    fn default() -> Self {
        Self(Mutex::new(Inner {
            policy: CloseBehavior::Ask,
            release_ui_in_background: false,
            settings_revision: 0,
            locale: crate::locale::system_locale(),
            // Keep the native tray hidden until persisted settings load. This
            // avoids briefly showing it for users who explicitly turned it off.
            show_menu_bar_icon: false,
            #[cfg(target_os = "macos")]
            macos_tray_prefs: None,
            background_available: cfg!(target_os = "macos"),
            background_checked: false,
            desktop_ready: false,
            main_ready: false,
            main_created_at: None,
            pending: None,
            resolving: false,
            releasing: None,
            release_confirmed: None,
            main_released: false,
            reopen_after_destroy: false,
            login_deferred: false,
            expect_empty_exit: false,
            pending_desktop_action: None,
            pending_mailto: std::collections::VecDeque::new(),
            pending_open_request: None,
            generation: 0,
            revision: 0,
            quit_timed_out: false,
            recovery_pending: false,
            startup_silent: None,
        }))
    }
}

impl LifecycleState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    platform: Platform,
    background_available: bool,
    /// This platform can show the unread number on the app icon.
    badge_available: bool,
    /// 当前桌面支持托盘提醒。
    tray_flash_available: bool,
    close_request_id: Option<u64>,
    release_request_id: Option<u64>,
    quitting: bool,
    quit_request_id: Option<u64>,
    quit_timed_out: bool,
    revision: u64,
}

fn tray_flash_available(background_available: bool) -> bool {
    cfg!(target_os = "windows") || (cfg!(target_os = "linux") && background_available)
}

fn snapshot(app: &AppHandle, state: &LifecycleState) -> Snapshot {
    let inner = state.lock();
    Snapshot {
        platform: window_chrome::current_platform(),
        background_available: inner.background_available,
        badge_available: crate::badge::SUPPORTED,
        tray_flash_available: tray_flash_available(inner.background_available),
        close_request_id: inner.pending,
        release_request_id: inner.releasing,
        quitting: crate::compose::is_quitting(app),
        quit_request_id: crate::compose::quit_generation(app),
        quit_timed_out: inner.quit_timed_out,
        revision: inner.revision,
    }
}

pub(crate) fn publish(app: &AppHandle) {
    let Some(state) = app.try_state::<LifecycleState>() else {
        return;
    };
    let cancelled = {
        let mut inner = state.lock();
        inner.revision += 1;
        if crate::compose::is_quitting(app) {
            inner.quit_timed_out = false;
            inner.pending = None;
            inner.resolving = false;
            inner.clear_releasing()
        } else {
            None
        }
    };
    if let Some(generation) = cancelled {
        record_release(app, generation, WindowReleaseStage::Cancelled);
    }
    let _ = app.emit_to(
        EventTarget::webview_window(MAIN_WINDOW),
        EVENT,
        snapshot(app, &state),
    );
    crate::tray::refresh(app);
}

pub(crate) fn quit_timed_out(app: &AppHandle) {
    if let Some(state) = app.try_state::<LifecycleState>() {
        state.lock().quit_timed_out = true;
        window_chrome::focus_main_window(app);
        publish(app);
    }
}

/// None means the user must choose, including when a remembered tray choice
/// cannot be fulfilled in the current desktop session.
fn close_action(policy: CloseBehavior, background_available: bool) -> Option<CloseBehavior> {
    match policy {
        CloseBehavior::Ask => None,
        CloseBehavior::Background if !background_available => None,
        other => Some(other),
    }
}

/// A page that never loaded cannot render the close prompt, so closing it
/// through the page would leave the window ignoring every close until the
/// process is killed. Only a window that has been on screen longer than
/// [`PAGE_BOOT_GRACE`] without a single call from its page qualifies; a page
/// still booting keeps the normal prompt.
fn close_bypasses_page(main_ready: bool, created: Option<Instant>, now: Instant) -> bool {
    !main_ready
        && created.is_some_and(|created| now.saturating_duration_since(created) >= PAGE_BOOT_GRACE)
}

/// Whether a close must bypass the page, recording it so a blank window is
/// visible in diagnostics.
pub(crate) fn close_without_page(app: &AppHandle) -> bool {
    let bypass = app.try_state::<LifecycleState>().is_some_and(|state| {
        let inner = state.lock();
        !inner.main_released
            && close_bypasses_page(inner.main_ready, inner.main_created_at, Instant::now())
    });
    if bypass {
        crate::diagnostics::record(
            app,
            mailx_core::diagnostics::DiagnosticEvent::CloseWithoutUi,
        );
    }
    bypass
}

pub(crate) fn close_main_requested(app: &AppHandle) {
    if crate::compose::is_quitting(app) {
        return;
    }
    let Some(state) = app.try_state::<LifecycleState>() else {
        return;
    };
    let action = {
        let mut inner = state.lock();
        if inner.main_released
            || inner.pending.is_some()
            || inner.resolving
            || inner.releasing.is_some()
        {
            return;
        }
        let action = close_action(inner.policy, inner.background_available);
        if action.is_none() {
            inner.generation += 1;
            inner.pending = Some(inner.generation);
        }
        action
    };
    match action {
        Some(CloseBehavior::Background) => {
            if enter_background(app).is_err() {
                ask_again(app);
            }
        }
        Some(CloseBehavior::Quit) => crate::compose::request_quit(app),
        _ => {
            window_chrome::focus_main_window(app);
            publish(app);
        }
    }
}

fn ask_again(app: &AppHandle) {
    if let Some(state) = app.try_state::<LifecycleState>() {
        let mut inner = state.lock();
        inner.generation += 1;
        inner.pending = Some(inner.generation);
        inner.resolving = false;
        inner.clear_releasing();
        drop(inner);
        window_chrome::focus_main_window(app);
        publish(app);
    }
}

fn enter_background(app: &AppHandle) -> Result<(), AppError> {
    let state = app.state::<LifecycleState>();
    if !state.lock().background_available {
        return Err(AppError::validation("backgroundUnavailable"));
    }
    let window = app
        .get_webview_window(MAIN_WINDOW)
        .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
    if window.is_visible().unwrap_or(false) {
        window_chrome::save_main_window_state(app);
    }
    window
        .hide()
        .map_err(|_| AppError::new(ErrorCode::Internal))?;
    #[cfg(target_os = "macos")]
    crate::tray::background(app);
    // Keep the hidden page alive until it acknowledges its saves. A page still
    // starting up will pick up the same generation in app_get_lifecycle.
    let release = {
        let mut inner = state.lock();
        if inner.release_ui_in_background {
            inner.generation += 1;
            inner.releasing = Some(inner.generation);
            inner.release_confirmed = None;
        }
        inner.releasing
    };
    if let Some(generation) = release {
        record_release(app, generation, WindowReleaseStage::Hidden);
        publish(app);
    }
    window_chrome::refresh_activity(app);
    Ok(())
}

fn abort_failed_release(app: &AppHandle, generation: u64) {
    let cleared = app.try_state::<LifecycleState>().is_some_and(|state| {
        let mut inner = state.lock();
        if inner.releasing == Some(generation) {
            inner.clear_releasing();
            true
        } else {
            false
        }
    });
    record_release(app, generation, WindowReleaseStage::DestroyFailed);
    if cleared {
        publish(app);
    }
}

fn destroy_main_for_background(app: &AppHandle, generation: u64) -> Result<(), AppError> {
    let state = app.state::<LifecycleState>();
    if !state.lock().can_release(generation)
        || crate::compose::is_quitting(app)
        || crate::compose::is_exiting(app)
    {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        abort_failed_release(app, generation);
        return Err(AppError::new(ErrorCode::Internal));
    };
    let Ok(visible) = window.is_visible() else {
        abort_failed_release(app, generation);
        return Err(AppError::new(ErrorCode::Internal));
    };
    if visible {
        cancel_releasing(app);
        return Ok(());
    }
    let (prev_main_ready, prev_desktop_ready) = {
        let mut inner = state.lock();
        if !inner.can_release(generation)
            || crate::compose::is_quitting(app)
            || crate::compose::is_exiting(app)
        {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let previous = (inner.main_ready, inner.desktop_ready);
        inner.main_ready = false;
        inner.desktop_ready = false;
        inner.releasing = None;
        inner.release_confirmed = None;
        inner.pending = None;
        inner.resolving = false;
        inner.main_released = true;
        previous
    };
    if window.destroy().is_err() {
        let mut inner = state.lock();
        inner.main_ready = prev_main_ready;
        inner.desktop_ready = prev_desktop_ready;
        inner.main_released = false;
        drop(inner);
        record_release(app, generation, WindowReleaseStage::DestroyFailed);
        publish(app);
        return Err(AppError::new(ErrorCode::Internal));
    }
    record_release(app, generation, WindowReleaseStage::DestroyQueued);
    if let Some(protocol) = app.try_state::<std::sync::Arc<crate::body_protocol::BodyProtocol>>() {
        protocol.revoke_all();
    }
    crate::print::close_all_print_windows(app);
    if let Some(inline) = app.try_state::<crate::compose::InlineComposerDraft>() {
        inline.clear();
    }
    window_chrome::refresh_activity(app);
    crate::tray::refresh(app);
    Ok(())
}

pub(crate) fn settings_changed(app: &AppHandle, snapshot: &SettingsSnapshot) {
    if let Some(state) = app.try_state::<LifecycleState>() {
        let mut inner = state.lock();
        if snapshot.revision < inner.settings_revision {
            return;
        }
        inner.settings_revision = snapshot.revision;
        inner.policy = snapshot.settings.general.close_behavior;
        inner.release_ui_in_background = snapshot.settings.general.release_ui_in_background;
        inner.locale = snapshot.effective_locale;
        inner.show_menu_bar_icon = snapshot.settings.general.show_menu_bar_icon;
        #[cfg(target_os = "macos")]
        {
            inner.macos_tray_prefs = Some((
                snapshot.settings.general.hide_dock_in_background,
                snapshot.settings.general.show_menu_bar_unread_count,
            ));
        }
        drop(inner);
        crate::tray::refresh(app);
    }
}

pub(crate) fn main_ready(app: &AppHandle) -> bool {
    app.try_state::<LifecycleState>()
        .is_some_and(|state| state.lock().main_ready)
}

pub(crate) fn desktop_ready(app: &AppHandle) -> bool {
    app.try_state::<LifecycleState>()
        .is_some_and(|state| state.lock().desktop_ready)
}

pub(crate) fn can_dispatch_desktop_action(app: &AppHandle) -> bool {
    let core_ready = app
        .try_state::<DesktopState>()
        .is_some_and(|state| state.core().is_ok());
    app.try_state::<LifecycleState>().is_some_and(|state| {
        let inner = state.lock();
        inner.desktop_ready || (inner.main_released && core_ready)
    })
}

pub(crate) fn is_main_released(app: &AppHandle) -> bool {
    app.try_state::<LifecycleState>()
        .is_some_and(|state| state.lock().main_released)
}

pub(crate) fn can_recreate_main_window(app: &AppHandle) -> bool {
    app.try_state::<LifecycleState>().is_some_and(|state| {
        let inner = state.lock();
        inner.main_released || inner.login_deferred
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn macos_tray_preferences(app: &AppHandle) -> Option<(bool, bool)> {
    app.state::<LifecycleState>().lock().macos_tray_prefs
}

pub(crate) fn set_login_startup_deferred(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    crate::tray::background(app);
    if let Some(state) = app.try_state::<LifecycleState>() {
        state.lock().login_deferred = true;
    }
}

pub(crate) fn mark_main_created(app: &AppHandle) {
    if let Some(state) = app.try_state::<LifecycleState>() {
        let mut inner = state.lock();
        inner.main_released = false;
        inner.login_deferred = false;
        inner.clear_releasing();
        inner.expect_empty_exit = false;
        inner.main_created_at = Some(Instant::now());
    }
}

pub(crate) fn cancel_releasing(app: &AppHandle) {
    let cancelled = app
        .try_state::<LifecycleState>()
        .and_then(|state| state.lock().clear_releasing());
    if let Some(generation) = cancelled {
        record_release(app, generation, WindowReleaseStage::Cancelled);
        publish(app);
    }
}

/// Called on the UI thread before showing an existing main window.
pub(crate) fn reopen_after_queued_destroy(app: &AppHandle) -> bool {
    let Some(state) = app.try_state::<LifecycleState>() else {
        return false;
    };
    let main_exists = app.get_webview_window(MAIN_WINDOW).is_some();
    let mut inner = state.lock();
    if inner.main_released && main_exists {
        inner.reopen_after_destroy = true;
        return true;
    }
    false
}

pub(crate) fn finish_main_destroy(app: &AppHandle) {
    let state = app.state::<LifecycleState>();
    let (reopen, released) = {
        let mut inner = state.lock();
        inner.main_ready = false;
        inner.main_created_at = None;
        (
            std::mem::take(&mut inner.reopen_after_destroy),
            inner.main_released.then_some(inner.generation),
        )
    };
    if let Some(generation) = released {
        record_release(app, generation, WindowReleaseStage::Destroyed);
    }
    if reopen {
        window_chrome::focus_main_window(app);
    }
}

pub(crate) fn expect_window_empty_exit(app: &AppHandle) {
    if let Some(state) = app.try_state::<LifecycleState>() {
        state.lock().expect_empty_exit = true;
    }
}

pub(crate) fn take_expected_window_empty_exit(app: &AppHandle) -> bool {
    app.try_state::<LifecycleState>().is_some_and(|state| {
        let mut inner = state.lock();
        let expected = inner.expect_empty_exit;
        inner.expect_empty_exit = false;
        expected
    })
}

pub(crate) fn dispatch_desktop_action(app: &AppHandle, payload: serde_json::Value) {
    let immediate = app.get_webview_window(MAIN_WINDOW).is_some() && desktop_ready(app);
    window_chrome::focus_main_window(app);
    if immediate {
        let _ = app.emit_to(
            EventTarget::webview_window(MAIN_WINDOW),
            DESKTOP_ACTION_EVENT,
            payload,
        );
    } else if let Some(state) = app.try_state::<LifecycleState>() {
        state.lock().pending_desktop_action = Some(payload);
    }
}

pub(crate) fn dispatch_mailto_to_main(app: &AppHandle, url: String) {
    let immediate = app.get_webview_window(MAIN_WINDOW).is_some() && desktop_ready(app);
    window_chrome::focus_main_window(app);
    if immediate {
        let _ = app.emit_to(
            EventTarget::webview_window(MAIN_WINDOW),
            DESKTOP_ACTION_EVENT,
            serde_json::json!({ "mailto": url }),
        );
    } else if let Some(state) = app.try_state::<LifecycleState>() {
        let mut inner = state.lock();
        if inner.pending_mailto.len() < MAX_PENDING_MAILTO {
            inner.pending_mailto.push_back(url);
        }
    }
}

pub(crate) fn dispatch_open_request(app: &AppHandle, request: crate::notifications::OpenRequest) {
    let immediate = app.get_webview_window(MAIN_WINDOW).is_some() && desktop_ready(app);
    if immediate {
        let _ = app.emit_to(
            EventTarget::webview_window(MAIN_WINDOW),
            crate::notifications::OPEN_EVENT,
            request,
        );
    } else if let Some(state) = app.try_state::<LifecycleState>() {
        state.lock().pending_open_request = Some(request);
    }
}

pub(crate) fn tray_options(app: &AppHandle) -> (SupportedLocale, bool, bool) {
    let core_ready = app
        .try_state::<DesktopState>()
        .is_some_and(|state| state.core().is_ok());
    let state = app.state::<LifecycleState>();
    let inner = state.lock();
    let actions_ready = inner.desktop_ready || (inner.main_released && core_ready);
    (inner.locale, inner.show_menu_bar_icon, actions_ready)
}

/// Called on the UI thread after the native tray and its host are checked.
pub(crate) fn set_background_available(app: &AppHandle, available: bool, checked: bool) {
    let state = app.state::<LifecycleState>();
    let (changed, cancelled) = {
        let mut inner = state.lock();
        let changed = inner.background_available != available;
        (changed, inner.update_background(available, checked))
    };
    if let Some(generation) = cancelled {
        record_release(app, generation, WindowReleaseStage::Cancelled);
    }
    let recover = state.lock().recovery_pending && !crate::tray::session_locked(app);
    resolve_startup_visibility(app);
    if recover && !crate::compose::is_quitting(app) && !crate::compose::is_exiting(app) {
        if is_main_released(app) {
            // 已提交销毁时由 Destroyed 回调重建，避免显示即将消失的旧窗口。
            state.lock().recovery_pending = false;
            window_chrome::focus_main_window(app);
        } else if let Some(window) = app.get_webview_window(MAIN_WINDOW)
            && !window.is_visible().unwrap_or(true)
        {
            // Restore discoverability without stealing focus from another app.
            if window.show().is_ok() {
                state.lock().recovery_pending = false;
            }
            window_chrome::refresh_activity(app);
        }
    }
    if !changed {
        return;
    }
    // Do not recurse through tray::refresh.
    state.lock().revision += 1;
    let _ = app.emit_to(
        EventTarget::webview_window(MAIN_WINDOW),
        EVENT,
        snapshot(app, &state),
    );
}

pub(crate) fn startup_prepared(app: &AppHandle, silent: bool, release_ui: bool) {
    app.state::<LifecycleState>().lock().startup_silent = Some((silent, release_ui));
    resolve_startup_visibility(app);
}

fn startup_visibility(silent: bool, checked: bool, available: bool) -> Option<bool> {
    if !silent {
        Some(true)
    } else if checked {
        Some(!available)
    } else {
        None
    }
}

fn resolve_startup_visibility(app: &AppHandle) {
    let state = app.state::<LifecycleState>();
    let activated = crate::autostart::user_activated(app);
    let main_exists = app.get_webview_window(MAIN_WINDOW).is_some();
    let decision = {
        let mut inner = state.lock();
        let Some((silent, release_ui)) = inner.startup_silent else {
            return;
        };
        let Some(show) =
            startup_visibility(silent, inner.background_checked, inner.background_available)
        else {
            return;
        };
        inner.startup_silent = None;
        if !show && release_ui && !activated && !main_exists {
            inner.login_deferred = false;
            inner.main_released = true;
        }
        (show, release_ui)
    };
    let (show, release_ui) = decision;
    if show || activated {
        window_chrome::focus_main_window(app);
    } else if !release_ui && app.get_webview_window(MAIN_WINDOW).is_none() {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if handle.get_webview_window(MAIN_WINDOW).is_none() {
                let _ = window_chrome::create_main_window(&handle, false);
            }
        });
    }
    window_chrome::refresh_activity(app);
    crate::tray::refresh(app);
}

pub(crate) fn setup(app: &AppHandle) {
    crate::tray::setup(app);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<DesktopState>().inner().clone();
        if let Ok(snapshot) = state.settings(|store| store.get()).await {
            settings_changed(&app, &snapshot);
        } else {
            // A failed settings read during login must still leave the Dock available.
            #[cfg(target_os = "macos")]
            {
                app.state::<LifecycleState>()
                    .lock()
                    .macos_tray_prefs
                    .get_or_insert((false, true));
                crate::tray::refresh(&app);
            }
        }
    });
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyArgs {}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum CloseChoice {
    Background,
    Quit,
    Cancel,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResolveArgs {
    request_id: u64,
    action: CloseChoice,
    remember: bool,
}

#[tauri::command]
pub(crate) fn app_get_lifecycle(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Snapshot>, ()> {
    let result = authorize(&window, "app_get_lifecycle")
        .and_then(|_| parse::<EmptyArgs>(request.body()))
        .map(|_| {
            let state = window.state::<LifecycleState>();
            let first = {
                let mut inner = state.lock();
                let first = !inner.main_ready;
                inner.main_ready = true;
                first
            };
            // The interface is running: a blank window never reaches this.
            if first && window.label() == MAIN_WINDOW {
                crate::diagnostics::record(
                    window.app_handle(),
                    mailx_core::diagnostics::DiagnosticEvent::UiBoot,
                );
            }
            snapshot(window.app_handle(), &state)
        });
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn app_resolve_close(
    window: WebviewWindow,
    desktop: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args =
        authorize(&window, "app_resolve_close").and_then(|_| parse::<ResolveArgs>(request.body()));
    let result = async {
        let args = args?;
        let app = window.app_handle();
        let state = app.state::<LifecycleState>();
        {
            let mut inner = state.lock();
            if inner.pending != Some(args.request_id)
                || inner.resolving
                || crate::compose::is_quitting(app)
            {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            if args.action == CloseChoice::Background && !inner.background_available {
                return Err(AppError::validation("backgroundUnavailable"));
            }
            inner.resolving = true;
        }
        let resolved = async {
            if args.remember && args.action != CloseChoice::Cancel {
                let choice = if args.action == CloseChoice::Background {
                    CloseBehavior::Background
                } else {
                    CloseBehavior::Quit
                };
                let snapshot = desktop
                    .settings(move |store| store.set_close_behavior(choice))
                    .await?;
                settings_changed(app, &snapshot);
                crate::commands::emit_settings_changed(app, &snapshot);
            }
            // A tray host can disappear or a menu quit can arrive while saving.
            if crate::compose::is_quitting(app) || state.lock().pending != Some(args.request_id) {
                return Ok(());
            }
            if args.action == CloseChoice::Background {
                // Order the hide and its release generation with native reopens.
                let (tx, rx) = tokio::sync::oneshot::channel();
                let handle = app.clone();
                app.run_on_main_thread(move || {
                    let current = handle.state::<LifecycleState>().lock().pending;
                    let result = if current == Some(args.request_id)
                        && !crate::compose::is_quitting(&handle)
                    {
                        enter_background(&handle)
                    } else {
                        Ok(())
                    };
                    let _ = tx.send(result);
                })
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
                rx.await.map_err(|_| AppError::new(ErrorCode::Internal))??;
            }
            {
                let mut inner = state.lock();
                inner.pending = None;
                inner.resolving = false;
            }
            if args.action == CloseChoice::Quit {
                crate::compose::request_quit(app);
            }
            Ok(())
        }
        .await;
        {
            let mut inner = state.lock();
            if inner.pending == Some(args.request_id) {
                inner.resolving = false;
            }
        }
        publish(app);
        resolved
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) fn app_quit(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    Ok(respond(
        authorize(&window, "app_quit")
            .and_then(|_| parse::<EmptyArgs>(request.body()))
            .map(|_| crate::compose::request_quit(window.app_handle())),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelQuitArgs {
    #[serde(default)]
    generation: Option<u64>,
}

#[tauri::command]
pub(crate) fn app_cancel_quit(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    Ok(respond(
        authorize(&window, "app_cancel_quit")
            .and_then(|_| parse::<CancelQuitArgs>(request.body()))
            .map(|args| match args.generation {
                Some(generation) => {
                    crate::compose::cancel_quit_generation(window.app_handle(), generation)
                }
                None => crate::compose::cancel_quit(window.app_handle()),
            }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmQuitArgs {
    generation: u64,
}

#[tauri::command]
pub(crate) fn app_confirm_quit(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    Ok(respond(
        authorize(&window, "app_confirm_quit")
            .and_then(|_| parse::<ConfirmQuitArgs>(request.body()))
            .and_then(|args| {
                crate::compose::confirm_main_quit(window.app_handle(), args.generation)
            }),
    ))
}

#[tauri::command]
pub(crate) fn app_confirm_background_release(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let result = authorize(&window, "app_confirm_background_release")
        .and_then(|_| parse::<ConfirmQuitArgs>(request.body()))
        .map(|args| {
            let app = window.app_handle();
            if crate::compose::is_quitting(app) || crate::compose::is_exiting(app) {
                return;
            }
            let generation = args.generation;
            if !app
                .state::<LifecycleState>()
                .lock()
                .confirm_release(generation)
            {
                // A reopen, tray loss, or duplicate confirmation already resolved
                // this generation; treat it as a no-op so the page does not report
                // a save failure after drafts have already been persisted.
                return;
            }
            record_release(app, generation, WindowReleaseStage::Confirmed);
            // Return before sleeping so the IPC callback completes while the hidden
            // WebView is still alive, then verify on the UI thread after CLOSE_SETTLE.
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(window_chrome::CLOSE_SETTLE).await;
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let _ = destroy_main_for_background(&handle, generation);
                });
            });
        });
    Ok(respond(result))
}

#[tauri::command]
pub(crate) fn app_cancel_background_release(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let result = authorize(&window, "app_cancel_background_release")
        .and_then(|_| parse::<CancelQuitArgs>(request.body()))
        .map(|args| {
            let app = window.app_handle();
            let cancelled = {
                let state = app.state::<LifecycleState>();
                let mut inner = state.lock();
                let matches = match args.generation {
                    Some(generation) => inner.releasing == Some(generation),
                    None => inner.releasing.is_some(),
                };
                if matches {
                    inner.clear_releasing()
                } else {
                    None
                }
            };
            if let Some(generation) = cancelled {
                record_release(app, generation, WindowReleaseStage::Cancelled);
                publish(app);
            }
        });
    Ok(respond(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadyArgs {
    ready: bool,
}

#[tauri::command]
pub(crate) fn app_desktop_ready(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    Ok(respond(
        authorize(&window, "app_desktop_ready")
            .and_then(|_| parse::<ReadyArgs>(request.body()))
            .map(|args| {
                let app = window.app_handle();
                let (pending_action, pending_mailto, pending_open) = {
                    let state = app.state::<LifecycleState>();
                    let mut inner = state.lock();
                    inner.desktop_ready = args.ready;
                    if args.ready {
                        (
                            inner.pending_desktop_action.take(),
                            std::mem::take(&mut inner.pending_mailto),
                            inner.pending_open_request.take(),
                        )
                    } else {
                        (None, std::collections::VecDeque::new(), None)
                    }
                };
                crate::tray::refresh(app);
                if let Some(action) = pending_action {
                    let _ = app.emit_to(
                        EventTarget::webview_window(MAIN_WINDOW),
                        DESKTOP_ACTION_EVENT,
                        action,
                    );
                }
                for url in pending_mailto {
                    let _ = app.emit_to(
                        EventTarget::webview_window(MAIN_WINDOW),
                        DESKTOP_ACTION_EVENT,
                        serde_json::json!({ "mailto": url }),
                    );
                }
                if let Some(open) = pending_open {
                    let _ = app.emit_to(
                        EventTarget::webview_window(MAIN_WINDOW),
                        crate::notifications::OPEN_EVENT,
                        open,
                    );
                }
            }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::ipc::InvokeBody;

    #[test]
    fn delayed_release_only_accepts_the_same_pending_window() {
        let state = LifecycleState::default();
        let mut inner = state.lock();
        inner.update_background(true, true);
        inner.releasing = Some(41);
        assert!(inner.can_release(41));
        inner.releasing = None;
        assert!(!inner.can_release(41));
        inner.releasing = Some(42);
        assert!(!inner.can_release(41));
        assert!(inner.can_release(42));
        inner.main_released = true;
        assert!(!inner.can_release(42));
    }

    #[test]
    fn losing_the_tray_invalidates_pending_release_even_after_recovery() {
        let state = LifecycleState::default();
        let mut inner = state.lock();
        inner.update_background(true, true);
        inner.releasing = Some(42);
        assert_eq!(inner.update_background(false, true), Some(42));
        assert!(inner.recovery_pending);
        assert!(!inner.can_release(42));
        inner.update_background(true, true);
        assert!(!inner.recovery_pending);
        assert!(!inner.can_release(42));
    }

    #[test]
    fn confirm_release_accepts_each_active_generation_at_most_once() {
        let state = LifecycleState::default();
        let mut inner = state.lock();
        inner.update_background(true, true);
        inner.releasing = Some(41);
        assert!(!inner.confirm_release(40));
        assert!(inner.confirm_release(41));
        assert!(!inner.confirm_release(41));
        assert!(inner.can_release(41));

        assert_eq!(inner.clear_releasing(), Some(41));
        assert!(!inner.confirm_release(41));

        inner.releasing = Some(42);
        assert!(inner.confirm_release(42));
        assert_eq!(inner.update_background(false, true), Some(42));
        assert!(!inner.confirm_release(42));
        inner.update_background(true, true);
        inner.releasing = Some(42);
        assert!(inner.confirm_release(42));
    }

    #[test]
    fn silent_login_startup_waits_for_a_probe_and_falls_back_to_a_visible_window() {
        assert_eq!(startup_visibility(false, false, false), Some(true));
        assert_eq!(startup_visibility(true, false, false), None);
        assert_eq!(startup_visibility(true, true, false), Some(true));
        assert_eq!(startup_visibility(true, true, true), Some(false));
    }

    #[test]
    fn remembered_background_requires_a_recovery_entry_but_quit_does_not() {
        for available in [false, true] {
            assert_eq!(close_action(CloseBehavior::Ask, available), None);
            assert_eq!(
                close_action(CloseBehavior::Quit, available),
                Some(CloseBehavior::Quit)
            );
        }
        assert_eq!(close_action(CloseBehavior::Background, false), None);
        assert_eq!(
            close_action(CloseBehavior::Background, true),
            Some(CloseBehavior::Background)
        );
    }

    #[test]
    fn close_choice_is_explicit_and_rejects_extra_fields() {
        let body = |value| InvokeBody::Json(value);
        assert!(
            parse::<ResolveArgs>(&body(
                serde_json::json!({"requestId":1,"action":"cancel","remember":true})
            ))
            .is_ok()
        );
        for value in [
            serde_json::json!({"requestId":1,"action":"quit"}),
            serde_json::json!({"requestId":1,"action":"hide","remember":true}),
            serde_json::json!({"requestId":1,"action":"quit","remember":false,"caller":"main"}),
        ] {
            assert!(parse::<ResolveArgs>(&body(value)).is_err());
        }
    }

    #[test]
    fn a_close_bypasses_a_page_that_never_booted() {
        let created = Instant::now();
        let booting = created + Duration::from_secs(1);
        let blank = created + PAGE_BOOT_GRACE + Duration::from_secs(1);
        // Still booting: the page may yet answer, so keep the prompt.
        assert!(!close_bypasses_page(false, Some(created), booting));
        // Long past the grace period with no call: the window must close.
        assert!(close_bypasses_page(false, Some(created), blank));
        // A page that reported itself is never bypassed, however long it runs.
        assert!(!close_bypasses_page(true, Some(created), blank));
        // No window means nothing to bypass.
        assert!(!close_bypasses_page(false, None, blank));
    }

    #[test]
    fn expected_empty_exit_is_consumed_once() {
        let state = LifecycleState::default();
        assert!(!state.lock().expect_empty_exit);
        state.lock().expect_empty_exit = true;
        let first = {
            let mut inner = state.lock();
            let expected = inner.expect_empty_exit;
            inner.expect_empty_exit = false;
            expected
        };
        let second = state.lock().expect_empty_exit;
        assert!(first);
        assert!(!second);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_flash_availability_follows_the_tray_host() {
        assert!(!tray_flash_available(false));
        assert!(tray_flash_available(true));
    }

    #[test]
    fn pending_mailto_queue_is_bounded_and_independent_of_desktop_action() {
        let state = LifecycleState::default();
        {
            let mut inner = state.lock();
            inner.pending_desktop_action = Some(serde_json::json!("settings"));
            for i in 0..12 {
                if inner.pending_mailto.len() < MAX_PENDING_MAILTO {
                    inner
                        .pending_mailto
                        .push_back(format!("mailto:u{i}@example.com"));
                }
            }
        }
        let inner = state.lock();
        assert_eq!(
            inner.pending_desktop_action,
            Some(serde_json::json!("settings"))
        );
        assert_eq!(inner.pending_mailto.len(), MAX_PENDING_MAILTO);
        assert_eq!(
            inner.pending_mailto.front().map(String::as_str),
            Some("mailto:u0@example.com")
        );
        assert_eq!(
            inner.pending_mailto.back().map(String::as_str),
            Some("mailto:u7@example.com")
        );
    }
}
