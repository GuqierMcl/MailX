//! Native-feeling custom title bar support.
//!
//! macOS keeps the system traffic lights over a transparent title bar; Windows
//! and Linux drop system decorations and the frontend draws the controls. The
//! host reports which controls to draw and performs title bar gestures the way
//! the operating system preferences say, instead of always toggling maximize.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

/// Saves the main window's geometry. In installed builds this delegates to
/// `tauri-plugin-window-state`; in portable builds (where that plugin is not
/// registered so `%APPDATA%` stays clean) it writes `<data_dir>/window-state.json`
/// only when the portable data directory is ready and writable.
pub(crate) fn save_main_window_state(app: &AppHandle) {
    if crate::storage_location::PORTABLE_BUILD {
        if let Some(storage) = app.try_state::<crate::storage_location::StorageLocationState>()
            && let Some(dir) = storage.portable_window_state_dir()
        {
            let window = app.get_webview_window(MAIN_WINDOW);
            crate::storage_location::window_state::save(window.as_ref(), &dir);
        }
    } else {
        use tauri_plugin_window_state::AppHandleExt;
        let _ = app.save_window_state(WINDOW_STATE_FLAGS);
    }
}

/// Applies the portable WebView2 user-data directory when configured (Windows
/// portable builds only; normal installed builds keep the OS local data path).
pub(crate) fn apply_portable_webview_data_dir<'a, R: Runtime, M: Manager<R>>(
    app: &AppHandle<R>,
    builder: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    #[cfg(windows)]
    if let Some(storage) = app.try_state::<crate::storage_location::StorageLocationState>()
        && let Some(webview_dir) = storage.webview_data_dir()
    {
        let _ = std::fs::create_dir_all(&webview_dir);
        return builder.data_directory(webview_dir);
    }
    #[cfg(not(windows))]
    let _ = app;
    builder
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
/// been seen, and on Windows the new taskbar button needs the unread overlay
/// (the repaint also puts the number back on the tray icon).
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

/// Shortest wait before a page that reported itself may be shown, so the boot
/// splash has painted instead of being replaced by an empty window. A page that
/// never reports itself is not shown at all; the stall watchdog rebuilds it.
const INITIAL_SHOW_FALLBACK: Duration = Duration::from_millis(450);

/// How often a hidden window checks whether its page has begun loading, so the
/// boot splash is shown as soon as it can render.
const SHOW_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// A first launch after an install has been seen to sit far longer than this
/// without a single page event, while a merely slow page reports itself well
/// before it. A page that never begins loading by then is rebuilt.
const PAGE_LOAD_GRACE: Duration = Duration::from_secs(8);

/// How many times a window whose page never began loading is rebuilt. Each
/// rebuild gets a fresh WebView and, with it, a fresh WebView2 browser process,
/// which is what a stalled page has been seen to need.
const PAGE_LOAD_REBUILDS: u32 = 2;

/// Time a rebuilt window waits for the previous browser process to release the
/// profile before its WebView is created.
const PAGE_LOAD_RETRY_DELAY: Duration = Duration::from_secs(2);

/// How far one main window's page got. Shared by the load callbacks, the show
/// fallback and the stall watchdog so none of them has to guess.
struct PageBoot {
    /// Whether the page should be shown once it can render.
    visible: AtomicBool,
    /// The document began loading, so the boot splash is on its way.
    started: AtomicBool,
    finished: AtomicBool,
    /// Whether the window was already shown for this attempt.
    shown: AtomicBool,
}

impl PageBoot {
    fn new(visible: bool) -> Self {
        Self {
            visible: AtomicBool::new(visible),
            started: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            shown: AtomicBool::new(false),
        }
    }

    /// The document said something, in either order: a page that finished
    /// without a recorded start still loaded.
    fn reported(&self) -> bool {
        self.started.load(Ordering::SeqCst) || self.finished.load(Ordering::SeqCst)
    }
}

/// Whether a window whose page has not reported itself after `waited` must be
/// rebuilt. A page that reported itself is never rebuilt, however slow.
fn page_is_stalled(reported: bool, waited: Duration) -> bool {
    !reported && waited >= PAGE_LOAD_GRACE
}

/// Whether another rebuild is allowed after `attempt` rebuilds.
fn may_rebuild(attempt: u32) -> bool {
    attempt < PAGE_LOAD_REBUILDS
}

fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Builds the main window from `tauri.conf.json` with platform title bar settings.
pub(crate) fn create_main_window(app: &AppHandle, visible: bool) -> tauri::Result<WebviewWindow> {
    create_main_window_attempt(app, visible, 0)
}

/// One attempt at the main window. `attempt` counts rebuilds already made, so
/// the watchdog stops after [`PAGE_LOAD_REBUILDS`].
fn create_main_window_attempt(
    app: &AppHandle,
    visible: bool,
    attempt: u32,
) -> tauri::Result<WebviewWindow> {
    let began = Instant::now();
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == MAIN_WINDOW)
        .cloned()
        .ok_or_else(|| tauri::Error::WindowNotFound)?;
    let navigation_app = app.clone();
    let boot = Arc::new(PageBoot::new(visible));
    let load_boot = boot.clone();
    // Created hidden: the window-state plugin restores size and position while
    // the window is built, and waiting for the initial page load avoids flashing
    // an empty window before the boot splash renders.
    let builder = apply_portable_webview_data_dir(
        app,
        style_builder(
            WebviewWindowBuilder::from_config(app, &config)?
                .visible(false)
                .focused(visible)
                .on_navigation(move |url| crate::body_protocol::navigation(&navigation_app, url))
                .on_page_load(move |window, payload| {
                    let finished = payload.event() == PageLoadEvent::Finished;
                    if finished {
                        load_boot.finished.store(true, Ordering::SeqCst);
                    } else {
                        load_boot.started.store(true, Ordering::SeqCst);
                    }
                    // A blank window after an update has to be told apart from a
                    // page that ran and failed: record how far the document got and
                    // how long it took to get there.
                    crate::diagnostics::record(
                        window.app_handle(),
                        DiagnosticEvent::WindowLoad {
                            stage: if finished {
                                WindowLoadStage::Finished
                            } else {
                                WindowLoadStage::Started
                            },
                            elapsed_ms: elapsed_ms(began),
                        },
                    );
                    if finished {
                        show_main_window(window.app_handle(), &load_boot);
                    }
                }),
        ),
    );
    let window = builder.build().inspect_err(|_| {
        crate::diagnostics::record(
            app,
            DiagnosticEvent::WindowBuildFailed {
                code: mailx_core::ErrorCode::Internal,
            },
        );
    })?;
    if crate::storage_location::PORTABLE_BUILD
        && let Some(storage) = app.try_state::<crate::storage_location::StorageLocationState>()
        && let Some(dir) = storage.portable_window_state_dir()
    {
        crate::storage_location::window_state::restore(&window, &dir);
    }
    let current_icon = crate::app_icon::current(app);
    if current_icon == mailx_core::AppIcon::Light {
        crate::app_icon::apply_to_window(&window, current_icon);
    }
    // WebView2 creation is where a first launch after an install has stalled.
    // Recording its cost tells that apart from a page that never loaded.
    crate::diagnostics::record(
        app,
        DiagnosticEvent::WindowBuild {
            elapsed_ms: elapsed_ms(began),
        },
    );
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    crate::trackpad::attach(&window);
    crate::webview_runtime::inspect(&window);
    watch_state(&window);
    crate::compose::watch_close(&window);
    crate::lifecycle::mark_main_created(app);
    crate::badge::refresh(app);
    // A main thread that cannot run its queue looks exactly like a stalled
    // WebView from the page's side. One probe tells them apart.
    if attempt == 0 {
        let probe = app.clone();
        tauri::async_runtime::spawn(async move {
            let handle = probe.clone();
            let _ = probe.run_on_main_thread(move || {
                crate::diagnostics::record(
                    &handle,
                    DiagnosticEvent::UiThreadReady {
                        elapsed_ms: elapsed_ms(began),
                    },
                );
            });
        });
    }
    // A second launch can arrive after the caller sampled intent but before
    // build() registered the main window. Sample once more after registration;
    // later callbacks can find and show the window themselves.
    if visible || crate::autostart::user_activated(app) {
        boot.visible.store(true, Ordering::SeqCst);
        let fallback_app = app.clone();
        let fallback_boot = boot.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(INITIAL_SHOW_FALLBACK).await;
            // Never show an empty WebView: without a page it is the blank white
            // rectangle users report. Wait for the document to report itself;
            // one that never does belongs to the stall watchdog.
            let mut waited = Duration::ZERO;
            while !fallback_boot.reported() && waited < PAGE_LOAD_GRACE {
                tokio::time::sleep(SHOW_POLL_INTERVAL).await;
                waited += SHOW_POLL_INTERVAL;
            }
            if fallback_boot.reported() {
                show_main_window(&fallback_app, &fallback_boot);
            }
        });
    }
    watch_page_load(app, visible, attempt, &boot);
    Ok(window)
}

/// Shows the main window once, unless it was already shown for this attempt or
/// the window is meant to stay hidden (a login launch the user has not opened).
fn show_main_window(app: &AppHandle, boot: &PageBoot) {
    if !boot.visible.load(Ordering::SeqCst) || boot.shown.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.show();
        let _ = window.set_focus();
        main_window_shown(app);
    }
}

/// Rebuilds the main window when its page never begins loading. A blank window
/// after an update has been seen to come from a WebView2 browser process that
/// never delivered a single navigation; a fresh WebView gets a new one.
fn watch_page_load(app: &AppHandle, visible: bool, attempt: u32, boot: &Arc<PageBoot>) {
    let app = app.clone();
    let boot = boot.clone();
    tauri::async_runtime::spawn(async move {
        let mut waited = Duration::ZERO;
        while !boot.reported() && waited < PAGE_LOAD_GRACE {
            tokio::time::sleep(SHOW_POLL_INTERVAL).await;
            waited += SHOW_POLL_INTERVAL;
        }
        if !page_is_stalled(boot.reported(), waited)
            || crate::compose::is_quitting(&app)
            || crate::lifecycle::is_main_released(&app)
            || app.get_webview_window(MAIN_WINDOW).is_none()
        {
            return;
        }
        crate::diagnostics::record(&app, DiagnosticEvent::WindowLoadStalled { attempt });
        if !may_rebuild(attempt) {
            crate::diagnostics::record(&app, DiagnosticEvent::WindowLoadFailed { attempt });
            // Nothing else can be tried: leave the window on screen so the
            // user can close it, as a reported blank window does today.
            show_main_window(&app, &boot);
            return;
        }
        // The page is not coming. Discard this WebView so the rebuild gets a
        // fresh browser process instead of the stalled one.
        let destroy = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(window) = destroy.get_webview_window(MAIN_WINDOW) {
                let _ = window.destroy();
            }
        });
        tokio::time::sleep(PAGE_LOAD_RETRY_DELAY).await;
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if crate::compose::is_quitting(&handle)
                || crate::lifecycle::is_main_released(&handle)
                || handle.get_webview_window(MAIN_WINDOW).is_some()
            {
                return;
            }
            let _ = create_main_window_attempt(&handle, visible, attempt + 1);
        });
    });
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
        // The system menu material behind a transparent webview; the frontend
        // draws the canvas translucent and keeps the islands opaque.
        .transparent(true)
        .effects(WindowEffectsConfig {
            effects: vec![Effect::Menu],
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
        if crate::storage_location::PORTABLE_BUILD && label == MAIN_WINDOW {
            match event {
                WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
                    if let Some(window) = app.get_webview_window(&label) {
                        crate::storage_location::window_state::record(&window);
                    }
                }
                WindowEvent::CloseRequested { .. } => {
                    save_main_window_state(&app);
                }
                _ => {}
            }
        }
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
    fn a_page_that_never_starts_is_rebuilt_only_a_bounded_number_of_times() {
        // A page that reported itself is never rebuilt, however slow.
        assert!(!page_is_stalled(true, PAGE_LOAD_GRACE));
        assert!(!page_is_stalled(true, PAGE_LOAD_GRACE * 2));
        // A page still within the grace period is left alone.
        assert!(!page_is_stalled(
            false,
            PAGE_LOAD_GRACE - Duration::from_millis(1)
        ));
        // One that never started is rebuilt, but only PAGE_LOAD_REBUILDS times.
        assert!(page_is_stalled(false, PAGE_LOAD_GRACE));
        assert!(may_rebuild(0));
        assert!(may_rebuild(PAGE_LOAD_REBUILDS - 1));
        assert!(!may_rebuild(PAGE_LOAD_REBUILDS));
        assert!(!may_rebuild(PAGE_LOAD_REBUILDS + 1));
    }

    #[test]
    fn a_hidden_window_never_reports_a_page() {
        let hidden = PageBoot::new(false);
        assert!(!hidden.visible.load(Ordering::SeqCst));
        assert!(!hidden.started.load(Ordering::SeqCst));
        assert!(!hidden.finished.load(Ordering::SeqCst));
        assert!(!hidden.shown.load(Ordering::SeqCst));
    }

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
