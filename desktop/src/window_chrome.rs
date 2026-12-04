//! Native-feeling custom title bar support.
//!
//! macOS keeps the system traffic lights over a transparent title bar; Windows
//! and Linux drop system decorations and the frontend draws the controls. The
//! host reports which controls to draw and performs title bar gestures the way
//! the operating system preferences say, instead of always toggling maximize.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mailx_core::Activity;
use mailx_core::diagnostics::{DiagnosticEvent, WindowLoadStage};
use serde::{Deserialize, Serialize};
use tauri::plugin::TauriPlugin;
use tauri::webview::PageLoadEvent;
use tauri::{
    AppHandle, Emitter, EventTarget, Manager, Runtime, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
#[cfg(target_os = "macos")]
use tauri::{
    utils::config::WindowEffectsConfig,
    window::{Effect, EffectState},
};
use tauri_plugin_window_state::StateFlags;

pub(crate) const MAIN_WINDOW: &str = "main";
const STATE_EVENT: &str = "mailx://window-state";

/// What the window-state plugin saves and restores. Two flags are left out on
/// purpose. DECORATIONS: this module owns the title bar style per platform.
/// VISIBLE: the plugin would persist "hidden" if the app is quit while hidden
/// (macOS Cmd+H), and the next launch would then never show the window.
pub(crate) const WINDOW_STATE_FLAGS: StateFlags = StateFlags::SIZE
    .union(StateFlags::POSITION)
    .union(StateFlags::MAXIMIZED)
    .union(StateFlags::FULLSCREEN);

/// Remembers the main window's size, position and maximized / fullscreen state
/// between launches. A saved position on a monitor that is gone is ignored by
/// the plugin, which leaves placement to the operating system.
pub(crate) fn window_state_plugin<R: Runtime>() -> TauriPlugin<R> {
    tauri_plugin_window_state::Builder::default()
        .with_state_flags(WINDOW_STATE_FLAGS)
        // Composer windows are placed by the host each time (v0.1 does not
        // remember their size or position).
        .with_filter(|label| label == MAIN_WINDOW)
        .build()
}

/// Windows: WebView2 settings that page scripts cannot be relied on for.
/// Keyboard accelerators are handled by the browser layer, and the form-data
/// prompts and touch gestures are not events at all. The plugin owns the
/// `unsafe` COM calls this workspace forbids; its own keyboard and pointer
/// script is not used (the frontend has one, with an exception for text fields),
/// and default context menus stay on so text fields keep their edit menu.
#[cfg(windows)]
pub(crate) fn browser_defaults_plugin<R: Runtime>() -> TauriPlugin<R> {
    use tauri_plugin_prevent_default::{Builder, Flags, PlatformOptions};
    Builder::new()
        .with_flags(Flags::empty())
        .platform(
            PlatformOptions::new()
                .browser_accelerator_keys(false)
                .swipe_navigation(false)
                .pinch_zoom(false)
                // A mail client must not offer to remember or autofill form data.
                .general_autofill(false)
                .password_autosave(false),
        )
        .build_with_manual_injection()
}

/// Brings an already-existing main window forward. Returns `false` when no main
/// window exists yet (or it has been released to background).
pub(crate) fn focus_existing_main_window<R: Runtime>(app: &AppHandle<R>) -> bool {
    crate::autostart::record_activation(app);
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    let _ = app.show();
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
    true
}

/// Brings the main window forward, recreating it when it was released to
/// background (or skipped during a silent login launch). Before the window
/// exists on initial startup, the activation is remembered for its creation.
pub(crate) fn focus_main_window(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || focus_main_on_ui_thread(&handle));
}

fn focus_main_on_ui_thread(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    crate::tray::foreground(app);
    if crate::lifecycle::reopen_after_queued_destroy(app) {
        return;
    }
    crate::lifecycle::cancel_releasing(app);
    if focus_existing_main_window(app) {
        main_window_shown(app);
        return;
    }
    if crate::compose::is_quitting(app) || !crate::lifecycle::can_recreate_main_window(app) {
        return;
    }
    // Never build the WebView inside the caller. On the main thread
    // `run_on_main_thread` runs the task inline, and on Windows the
    // single-instance handler is a cross-process SendMessage (WM_COPYDATA):
    // WebView2 cannot finish creating there, so the new window never appears
    // and the main thread hangs. Posting from a worker queues the task on the
    // event loop, so it runs after the caller has returned.
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let main = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            if crate::compose::is_quitting(&main) {
                return;
            }
            if focus_existing_main_window(&main) {
                main_window_shown(&main);
                return;
            }
            if create_main_window(&main, true).is_ok() {
                #[cfg(target_os = "macos")]
                let _ = main.show();
            }
        });
    });
}

/// The main window was just shown or brought forward, possibly without a
/// focus event (one created already focused gets none): a tray flash has
/// been seen, and on Windows the new taskbar button needs the unread overlay.
fn main_window_shown(app: &AppHandle) {
    crate::tray::stop_flashing(app);
    crate::badge::reapply(app);
}

/// Traffic light inset for the 40px title bar. wry treats `y` as the height of
/// the title bar container minus one button, and the buttons keep their native
/// ~9pt bottom margin inside it, so their top lands at about `y - 9`: 22 centres
/// the 14pt buttons at 20pt.
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHT_POSITION: tauri::LogicalPosition<f64> = tauri::LogicalPosition::new(16.0, 22.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Platform {
    Macos,
    Windows,
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) enum WindowButton {
    Minimize,
    Maximize,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WindowState {
    maximized: bool,
    fullscreen: bool,
    focused: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WindowChrome {
    platform: Platform,
    /// Controls drawn by the frontend before the title content.
    leading: Vec<WindowButton>,
    /// Controls drawn by the frontend after the title content.
    trailing: Vec<WindowButton>,
    state: WindowState,
    /// The window material shows through a transparent webview, so the frontend
    /// may draw the canvas translucent. Only macOS applies one today.
    translucent: bool,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WindowAction {
    Minimize,
    ToggleMaximize,
    ToggleFullscreen,
    Close,
    StartDragging,
    TitleBarDoubleClick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Windows has no title bar double-click preference; it always toggles maximize.
#[cfg_attr(target_os = "windows", allow(dead_code))]
enum TitleBarGesture {
    ToggleMaximize,
    Minimize,
    Nothing,
}

/// Upper bound on waiting for the initial HTML/logo paint before showing the
/// main window, so a slow dev server or asset stall never leaves it invisible.
const INITIAL_SHOW_FALLBACK: Duration = Duration::from_millis(450);

/// Builds the main window from `tauri.conf.json` with platform title bar settings.
pub(crate) fn create_main_window(app: &AppHandle, visible: bool) -> tauri::Result<WebviewWindow> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == MAIN_WINDOW)
        .cloned()
        .ok_or_else(|| tauri::Error::WindowNotFound)?;
    let navigation_app = app.clone();
    let show_on_load = Arc::new(AtomicBool::new(visible));
    let shown = Arc::new(AtomicBool::new(false));
    let load_show_flag = show_on_load.clone();
    let load_shown = shown.clone();
    // Created hidden: the window-state plugin restores size and position while
    // the window is built, and waiting for the initial page load avoids flashing
    // an empty window before the boot splash renders.
    let builder = style_builder(
        WebviewWindowBuilder::from_config(app, &config)?
            .visible(false)
            .focused(visible)
            .on_navigation(move |url| crate::body_protocol::navigation(&navigation_app, url))
            .on_page_load(move |window, payload| {
                let finished = payload.event() == PageLoadEvent::Finished;
                // A blank window after an update has to be told apart from a
                // page that ran and failed: record how far the document got.
                crate::diagnostics::record(
                    window.app_handle(),
                    DiagnosticEvent::WindowLoad {
                        stage: if finished {
                            WindowLoadStage::Finished
                        } else {
                            WindowLoadStage::Started
                        },
                    },
                );
                if finished
                    && load_show_flag.load(Ordering::SeqCst)
                    && !load_shown.swap(true, Ordering::SeqCst)
                {
                    let _ = window.show();
                    let _ = window.set_focus();
                    main_window_shown(window.app_handle());
                }
            }),
    );
    let window = builder.build().inspect_err(|_| {
        crate::diagnostics::record(
            app,
            DiagnosticEvent::WindowBuildFailed {
                code: mailx_core::ErrorCode::Internal,
            },
        );
    })?;
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    crate::trackpad::attach(&window);
    watch_state(&window);
    crate::compose::watch_close(&window);
    crate::lifecycle::mark_main_created(app);
    crate::badge::refresh(app);
    // A second launch can arrive after the caller sampled intent but before
    // build() registered the main window. Sample once more after registration;
    // later callbacks can find and show the window themselves.
    if visible || crate::autostart::user_activated(app) {
        show_on_load.store(true, Ordering::SeqCst);
        let fallback_app = app.clone();
        let fallback_shown = shown.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(INITIAL_SHOW_FALLBACK).await;
            if !fallback_shown.swap(true, Ordering::SeqCst)
                && let Some(window) = fallback_app.get_webview_window(MAIN_WINDOW)
            {
                let _ = window.show();
                let _ = window.set_focus();
                main_window_shown(&fallback_app);
            }
        });
    }
    Ok(window)
}

/// The platform title bar treatment shared by every window: macOS keeps the
/// traffic lights over a transparent title bar, other platforms drop system
/// decorations and the frontend draws the controls.
pub(crate) fn style_builder<'a, R: tauri::Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(TRAFFIC_LIGHT_POSITION)
        // No link preview popup on long press; the builder method is macOS-only.
        .allow_link_preview(false)
        // The system sidebar material behind a transparent webview; the frontend
        // draws the canvas translucent and keeps the islands opaque.
        .transparent(true)
        .effects(WindowEffectsConfig {
            effects: vec![Effect::Sidebar],
            state: Some(EffectState::FollowsWindowActiveState),
            radius: None,
            color: None,
            interactive: false,
        });
    #[cfg(not(target_os = "macos"))]
    let builder = builder.decorations(false);
    builder
}

pub(crate) fn chrome(window: &WebviewWindow) -> WindowChrome {
    let (leading, trailing) = button_layout();
    WindowChrome {
        platform: current_platform(),
        leading,
        trailing,
        state: read_state(window, None),
        translucent: cfg!(target_os = "macos"),
    }
}

/// The app theme the user chose; the window follows it so the window material
/// matches the page.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WindowTheme {
    System,
    Light,
    Dark,
}

pub(crate) fn set_theme(window: &WebviewWindow, theme: WindowTheme) -> tauri::Result<()> {
    window.set_theme(match theme {
        WindowTheme::System => None,
        WindowTheme::Light => Some(tauri::Theme::Light),
        WindowTheme::Dark => Some(tauri::Theme::Dark),
    })
}

pub(crate) fn perform(window: &WebviewWindow, action: WindowAction) -> tauri::Result<()> {
    match action {
        WindowAction::Minimize => window.minimize(),
        WindowAction::ToggleMaximize => toggle_maximize(window),
        WindowAction::ToggleFullscreen => window.set_fullscreen(!window.is_fullscreen()?),
        WindowAction::Close => window.close(),
        WindowAction::StartDragging => window.start_dragging(),
        WindowAction::TitleBarDoubleClick => match title_bar_double_click() {
            TitleBarGesture::ToggleMaximize => toggle_maximize(window),
            TitleBarGesture::Minimize => window.minimize(),
            TitleBarGesture::Nothing => Ok(()),
        },
    }
}

fn toggle_maximize(window: &WebviewWindow) -> tauri::Result<()> {
    if window.is_maximized()? {
        window.unmaximize()
    } else {
        window.maximize()
    }
}

fn read_state(window: &WebviewWindow, focused: Option<bool>) -> WindowState {
    WindowState {
        maximized: window.is_maximized().unwrap_or(false),
        fullscreen: window.is_fullscreen().unwrap_or(false),
        focused: focused.unwrap_or_else(|| window.is_focused().unwrap_or(true)),
    }
}

/// How the sync should treat the app: someone is looking at the window, or not.
/// A locked screen is "not": the window loses focus, and that is exactly when a
/// new-mail notification is wanted, so the sync keeps going on the slow rhythm.
/// Sleep is not reported to windows on desktop and needs no handling: a
/// sleeping computer runs no timers, and the first round after waking is due.
pub(crate) fn activity_of(focused: bool, visible: bool, minimized: bool) -> Activity {
    if focused && visible && !minimized {
        Activity::Active
    } else {
        Activity::Background
    }
}

/// The app is in front when any of its windows is. `focused` is the focus the
/// event just reported for `current`, which its window may not show yet.
fn app_activity(app: &AppHandle, current: &str, focused: Option<bool>) -> Activity {
    any_active(app.webview_windows().iter().map(|(label, window)| {
        read_activity(window, if label == current { focused } else { None })
    }))
}

/// Explicit visibility changes may not emit a focus/resize event on every OS.
pub(crate) fn refresh_activity(app: &AppHandle) {
    if let Some(state) = app.try_state::<crate::state::DesktopState>() {
        state.set_activity(app_activity(app, MAIN_WINDOW, None));
    }
}

pub(crate) fn any_active(activities: impl IntoIterator<Item = Activity>) -> Activity {
    if activities
        .into_iter()
        .any(|activity| activity == Activity::Active)
    {
        Activity::Active
    } else {
        Activity::Background
    }
}

fn read_activity(window: &WebviewWindow, focused: Option<bool>) -> Activity {
    activity_of(
        focused.unwrap_or_else(|| window.is_focused().unwrap_or(false)),
        window.is_visible().unwrap_or(false),
        window.is_minimized().unwrap_or(false),
    )
}

/// Pushes maximize, fullscreen and focus changes so controls can switch glyphs
/// and dim like native ones. Only changes are emitted, not every resize step.
/// The same events tell the sync whether the app is in front: any of its
/// windows (the main window or a composer) being in front counts.
pub(crate) fn watch_state(window: &WebviewWindow) {
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    let last = Mutex::new(None);
    window.on_window_event(move |event| {
        let focused = match event {
            WindowEvent::Focused(focused) => Some(*focused),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => None,
            _ => return,
        };
        let Some(window) = app.get_webview_window(&label) else {
            return;
        };
        // Minimizing and hiding arrive as resizes or focus changes; the core
        // ignores repeats, so reporting on every one of them is cheap.
        if let Some(state) = app.try_state::<crate::state::DesktopState>() {
            state.set_activity(app_activity(&app, &label, focused));
        }
        // The main window in front: a tray flash has been seen, and on
        // Windows a taskbar button that came back needs its overlay again.
        if label == MAIN_WINDOW && focused == Some(true) {
            #[cfg(target_os = "macos")]
            crate::tray::foreground(&app);
            main_window_shown(&app);
        }
        let state = read_state(&window, focused);
        let Ok(mut last) = last.lock() else {
            return;
        };
        if *last != Some(state) {
            *last = Some(state);
            let _ = app.emit_to(EventTarget::webview_window(&label), STATE_EVENT, state);
        }
    });
}

pub(crate) fn current_platform() -> Platform {
    if cfg!(target_os = "macos") {
        Platform::Macos
    } else if cfg!(target_os = "windows") {
        Platform::Windows
    } else {
        Platform::Linux
    }
}

#[cfg(target_os = "macos")]
fn button_layout() -> (Vec<WindowButton>, Vec<WindowButton>) {
    // The system draws the traffic lights.
    (Vec::new(), Vec::new())
}

#[cfg(target_os = "windows")]
fn button_layout() -> (Vec<WindowButton>, Vec<WindowButton>) {
    use WindowButton::{Close, Maximize, Minimize};
    (Vec::new(), vec![Minimize, Maximize, Close])
}

#[cfg(target_os = "linux")]
fn button_layout() -> (Vec<WindowButton>, Vec<WindowButton>) {
    let layout = linux::gtk_setting("gtk-decoration-layout");
    parse_decoration_layout(layout.as_deref().unwrap_or("menu:minimize,maximize,close"))
}

/// Parses GTK's `gtk-decoration-layout`, e.g. `"icon:minimize,maximize,close"`;
/// buttons before the colon go on the left. Non-button entries are ignored.
#[cfg(any(target_os = "linux", test))]
fn parse_decoration_layout(layout: &str) -> (Vec<WindowButton>, Vec<WindowButton>) {
    let buttons = |side: &str| {
        side.split(',')
            .filter_map(|name| match name.trim() {
                "minimize" => Some(WindowButton::Minimize),
                "maximize" => Some(WindowButton::Maximize),
                "close" => Some(WindowButton::Close),
                _ => None,
            })
            .collect()
    };
    match layout.split_once(':') {
        Some((leading, trailing)) => (buttons(leading), buttons(trailing)),
        None => (buttons(layout), Vec::new()),
    }
}

#[cfg(target_os = "macos")]
fn title_bar_double_click() -> TitleBarGesture {
    use objc2_foundation::{NSString, NSUserDefaults};

    // System Settings > Desktop & Dock > "Double-click a window's title bar to".
    let defaults = NSUserDefaults::standardUserDefaults();
    let action = defaults.stringForKey(&NSString::from_str("AppleActionOnDoubleClick"));
    match action {
        Some(action) => macos_double_click_gesture(&action.to_string()),
        // Older systems only stored a minimize flag.
        None if defaults.boolForKey(&NSString::from_str("AppleMiniaturizeOnDoubleClick")) => {
            TitleBarGesture::Minimize
        }
        None => TitleBarGesture::ToggleMaximize,
    }
}

/// "Fill" has no public window API; zoom is the closest native behaviour.
#[cfg(any(target_os = "macos", test))]
fn macos_double_click_gesture(action: &str) -> TitleBarGesture {
    match action {
        "Minimize" => TitleBarGesture::Minimize,
        "None" => TitleBarGesture::Nothing,
        _ => TitleBarGesture::ToggleMaximize,
    }
}

#[cfg(target_os = "windows")]
fn title_bar_double_click() -> TitleBarGesture {
    TitleBarGesture::ToggleMaximize
}

#[cfg(target_os = "linux")]
fn title_bar_double_click() -> TitleBarGesture {
    linux_double_click_gesture(
        linux::gtk_setting("gtk-titlebar-double-click")
            .as_deref()
            .unwrap_or("toggle-maximize"),
    )
}

/// `lower` and `menu` need window manager calls a webview gesture cannot make.
#[cfg(any(target_os = "linux", test))]
fn linux_double_click_gesture(action: &str) -> TitleBarGesture {
    match action {
        "toggle-maximize" => TitleBarGesture::ToggleMaximize,
        "minimize" => TitleBarGesture::Minimize,
        _ => TitleBarGesture::Nothing,
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use gtk::prelude::ObjectExt;

    /// Reads a string GtkSettings property. Must run on the GTK main thread,
    /// which is where Tauri runs synchronous commands.
    pub(super) fn gtk_setting(name: &str) -> Option<String> {
        let settings = gtk::Settings::default()?;
        settings.find_property(name)?;
        settings.property::<Option<String>>(name)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_app_is_in_front_when_any_window_is() {
        use mailx_core::Activity::{Active, Background};
        assert_eq!(any_active([]), Background);
        assert_eq!(any_active([Background, Background]), Background);
        // A composer in front while the main window is minimized or behind.
        assert_eq!(any_active([Background, Active]), Active);
        assert_eq!(any_active([Active, Background]), Active);
    }

    #[test]
    fn only_a_focused_visible_unminimized_window_counts_as_in_front() {
        use mailx_core::Activity::{Active, Background};
        for focused in [false, true] {
            for visible in [false, true] {
                for minimized in [false, true] {
                    let expected = if focused && visible && !minimized {
                        Active
                    } else {
                        Background
                    };
                    assert_eq!(
                        activity_of(focused, visible, minimized),
                        expected,
                        "focused={focused} visible={visible} minimized={minimized}"
                    );
                }
            }
        }
    }

    use super::*;
    use WindowButton::{Close, Maximize, Minimize};

    #[test]
    fn decoration_layout_splits_sides_and_skips_non_buttons() {
        assert_eq!(
            parse_decoration_layout("icon:minimize,maximize,close"),
            (vec![], vec![Minimize, Maximize, Close])
        );
        assert_eq!(
            parse_decoration_layout("close,minimize:menu"),
            (vec![Close, Minimize], vec![])
        );
        assert_eq!(
            parse_decoration_layout("appmenu:close"),
            (vec![], vec![Close])
        );
        assert_eq!(parse_decoration_layout(""), (vec![], vec![]));
    }

    #[test]
    fn double_click_preferences_map_to_gestures() {
        assert_eq!(
            macos_double_click_gesture("Maximize"),
            TitleBarGesture::ToggleMaximize
        );
        assert_eq!(
            macos_double_click_gesture("Fill"),
            TitleBarGesture::ToggleMaximize
        );
        assert_eq!(
            macos_double_click_gesture("Minimize"),
            TitleBarGesture::Minimize
        );
        assert_eq!(macos_double_click_gesture("None"), TitleBarGesture::Nothing);
        assert_eq!(
            linux_double_click_gesture("toggle-maximize"),
            TitleBarGesture::ToggleMaximize
        );
        assert_eq!(
            linux_double_click_gesture("minimize"),
            TitleBarGesture::Minimize
        );
        assert_eq!(
            linux_double_click_gesture("lower"),
            TitleBarGesture::Nothing
        );
    }

    #[test]
    fn window_state_never_restores_decorations_or_visibility() {
        assert!(!WINDOW_STATE_FLAGS.contains(StateFlags::DECORATIONS));
        assert!(!WINDOW_STATE_FLAGS.contains(StateFlags::VISIBLE));
        for kept in [
            StateFlags::SIZE,
            StateFlags::POSITION,
            StateFlags::MAXIMIZED,
            StateFlags::FULLSCREEN,
        ] {
            assert!(WINDOW_STATE_FLAGS.contains(kept), "{kept:?}");
        }
    }

    #[test]
    fn a_second_launch_before_the_window_exists_is_ignored() {
        let app = tauri::test::mock_app();
        focus_existing_main_window(app.handle());
        assert!(app.get_webview_window(MAIN_WINDOW).is_none());
    }

    #[test]
    fn an_early_manual_launch_is_remembered_before_the_login_window_is_created() {
        let app = tauri::test::mock_app();
        app.manage(crate::autostart::StartupIntent::default());
        assert!(!crate::autostart::user_activated(app.handle()));
        focus_existing_main_window(app.handle());
        assert!(crate::autostart::user_activated(app.handle()));
    }

    // The mock runtime reports every window as visible, so showing and focusing
    // can only be checked for not failing here; the real effect needs a real window.
    #[test]
    fn a_second_launch_with_a_running_window_leaves_the_windows_in_place() {
        let app = tauri::test::mock_app();
        for label in [MAIN_WINDOW, "other"] {
            WebviewWindowBuilder::new(&app, label, tauri::WebviewUrl::default())
                .build()
                .unwrap();
        }
        focus_existing_main_window(app.handle());
        assert!(app.get_webview_window(MAIN_WINDOW).is_some());
        assert!(app.get_webview_window("other").is_some());
    }
}
