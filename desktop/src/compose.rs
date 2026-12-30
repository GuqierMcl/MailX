//! Composer windows and the sending commands.
//!
//! One window per draft, labelled `composer-{draftId}`, loading the same
//! frontend bundle as the main window with `?composer={draftId}`. Which
//! commands each window may call is decided in `window_access`; the principal
//! given to the core comes from the window kind, never from the request.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mailx_core::{AccountRemoval, ApiResult, AppError, DraftChanged, ErrorCode, OutboxChanged};
use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Emitter, EventTarget, Manager, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

use crate::commands::{authorize, parse, respond};
use crate::rpc_bridge::desktop_rpc_commands;
use crate::state::DesktopState;
use crate::window_access::{self, WindowKind, composer_label, parse_draft_id};
use crate::window_chrome::{self, MAIN_WINDOW};

/// Pushed to every composer for an explicit application quit: save, then acknowledge
/// the generation with `composer_close`, or cancel with `composer_cancel_close`.
const APP_CLOSING_EVENT: &str = "mailx://app-closing";
/// Pushed to a composer when the system asked to close it (red button, Alt+F4,
/// the drawn close button): flush the draft, then call `composer_close`.
const CLOSE_REQUESTED_EVENT: &str = "mailx://composer-close-requested";

const CLOSE_CANCELLED_EVENT: &str = "mailx://app-close-cancelled";
/// A slow draft or SMTP transaction cancels quitting; it never forces data loss.
const QUIT_WAIT_LIMIT: Duration = Duration::from_secs(30);
/// How long a closing composer stays off screen before its webview is destroyed.
/// Tearing down a webview that is still the visible content of a window crashed
/// macOS WebKit mid-refresh; two frames let the display callbacks already queued
/// drain against a page that is no longer being refreshed.
const CLOSE_SETTLE: Duration = Duration::from_millis(32);
const WINDOW_WIDTH: f64 = 760.0;
const WINDOW_HEIGHT: f64 = 680.0;
const MIN_WIDTH: f64 = 520.0;
const MIN_HEIGHT: f64 = 420.0;
/// Upper bound on persisted logical composer dimensions so a corrupt file
/// cannot overflow physical pixel conversions.
const MAX_REMEMBERED_LOGICAL_EXTENT: f64 = 16_384.0;
/// Tolerance in logical pixels for ignoring initial OS layout / cross-monitor
/// DPI events until the user actually resizes a composer window.
const USER_RESIZE_EPSILON_LOGICAL: f64 = 2.0;
const COMPOSER_WINDOW_STATE_FILE: &str = ".composer-window-state.json";
const PORTABLE_COMPOSER_WINDOW_STATE_FILE: &str = "composer-window-state.json";
/// Offset of each later composer from the centred position, in logical pixels.
const CASCADE_STEP: f64 = 32.0;
/// Composers cascade over this many positions, then start again.
const CASCADE_SLOTS: usize = 8;
/// Space kept between the composer and the app window's edge when the app
/// window is smaller than the preferred size, in logical pixels.
const CENTER_MARGIN: f64 = 24.0;

/// Last normal (non-minimized, non-maximized, non-fullscreen) logical size of
/// an independent composer window, persisted per desktop device.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedComposerSize {
    pub(crate) width: f64,
    pub(crate) height: f64,
}

impl SavedComposerSize {
    pub(crate) fn sanitize(width: f64, height: f64) -> Option<Self> {
        if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
            return None;
        }
        Some(Self {
            width: width.clamp(MIN_WIDTH, MAX_REMEMBERED_LOGICAL_EXTENT),
            height: height.clamp(MIN_HEIGHT, MAX_REMEMBERED_LOGICAL_EXTENT),
        })
    }
}

#[derive(Default)]
struct ComposerSizeCache {
    current: Option<SavedComposerSize>,
    dirty: bool,
}

/// Remembers the last user-resized logical dimensions of independent composer
/// windows so subsequent composer windows open at that size while keeping
/// main-window centering and cascade positioning.
#[derive(Default)]
pub(crate) struct ComposerWindowState {
    cache: Mutex<ComposerSizeCache>,
    /// Serializes disk flushes across concurrent composer closes without
    /// blocking `WindowEvent::Resized` updates on `cache`.
    io_lock: Mutex<()>,
}

impl ComposerWindowState {
    fn lock(&self) -> std::sync::MutexGuard<'_, ComposerSizeCache> {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn get(&self) -> Option<SavedComposerSize> {
        self.lock().current
    }

    fn load(&self, size: Option<SavedComposerSize>) {
        let mut cache = self.lock();
        if cache.current.is_none() && !cache.dirty {
            cache.current = size;
        }
    }

    fn record(&self, size: SavedComposerSize) {
        let mut cache = self.lock();
        if cache.current != Some(size) {
            cache.current = Some(size);
            cache.dirty = true;
        }
    }

    fn take_dirty(&self) -> Option<SavedComposerSize> {
        let cache = self.lock();
        if cache.dirty { cache.current } else { None }
    }

    fn mark_flushed(&self, written: SavedComposerSize) {
        let mut cache = self.lock();
        if cache.current == Some(written) {
            cache.dirty = false;
        }
    }

    fn flush_to_path(&self, path: &std::path::Path) {
        let _io_guard = self
            .io_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while let Some(size) = self.take_dirty() {
            if write_saved_composer_size(path, size).is_ok() {
                self.mark_flushed(size);
            } else {
                break;
            }
        }
    }
}

/// Tracks whether the user actually resized a given composer window, ignoring
/// initial OS creation / show layout events and cross-monitor DPI moves.
struct ComposerResizeTracker {
    initial_logical: (f64, f64),
    user_resized: bool,
}

impl ComposerResizeTracker {
    fn new(initial_logical: (f64, f64)) -> Self {
        Self {
            initial_logical,
            user_resized: false,
        }
    }

    fn record(
        &mut self,
        physical: (u32, u32),
        scale: f64,
        minimized: bool,
        maximized: bool,
        fullscreen: bool,
    ) -> Option<SavedComposerSize> {
        if physical.0 == 0
            || physical.1 == 0
            || !(scale.is_finite() && scale > 0.0)
            || minimized
            || maximized
            || fullscreen
        {
            return None;
        }
        let logical_w = f64::from(physical.0) / scale;
        let logical_h = f64::from(physical.1) / scale;
        if !self.user_resized {
            if (logical_w - self.initial_logical.0).abs() <= USER_RESIZE_EPSILON_LOGICAL
                && (logical_h - self.initial_logical.1).abs() <= USER_RESIZE_EPSILON_LOGICAL
            {
                return None;
            }
            self.user_resized = true;
        }
        SavedComposerSize::sanitize(logical_w, logical_h)
    }
}

fn composer_window_state_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    if crate::storage_location::PORTABLE_BUILD {
        let storage = app.try_state::<crate::storage_location::StorageLocationState>()?;
        let dir = storage.portable_window_state_dir()?;
        Some(dir.join(PORTABLE_COMPOSER_WINDOW_STATE_FILE))
    } else {
        let dir = app.path().app_config_dir().ok()?;
        Some(dir.join(COMPOSER_WINDOW_STATE_FILE))
    }
}

fn read_saved_composer_size(file_path: &std::path::Path) -> Option<SavedComposerSize> {
    let raw = std::fs::read(file_path).ok()?;
    let parsed: SavedComposerSize = serde_json::from_slice(&raw).ok()?;
    SavedComposerSize::sanitize(parsed.width, parsed.height)
}

fn write_saved_composer_size(
    file_path: &std::path::Path,
    size: SavedComposerSize,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(&size).map_err(std::io::Error::other)?;
    let Some(dir) = file_path.parent() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "missing parent directory",
        ));
    };
    std::fs::create_dir_all(dir)?;
    let file_name = file_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(COMPOSER_WINDOW_STATE_FILE);
    let tmp = dir.join(format!("{file_name}.{}.tmp", uuid::Uuid::new_v4()));
    if let Err(err) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(rename_err) = std::fs::rename(&tmp, file_path) {
        // Windows `rename` over an existing file fails with `AlreadyExists`;
        // swap through a temporary `.bak` path so a failed replacement rolls
        // back instead of deleting the previous state file.
        #[cfg(windows)]
        {
            let backup = dir.join(format!("{file_name}.{}.bak", uuid::Uuid::new_v4()));
            let moved_old = std::fs::rename(file_path, &backup).is_ok();
            if std::fs::rename(&tmp, file_path).is_ok() {
                if moved_old {
                    let _ = std::fs::remove_file(&backup);
                }
                return Ok(());
            }
            if moved_old {
                let _ = std::fs::rename(&backup, file_path);
            }
        }
        let _ = std::fs::remove_file(&tmp);
        return Err(rename_err);
    }
    Ok(())
}

/// Loads the persisted composer window size on startup without blocking or
/// failing launch when the file is missing or corrupt.
pub(crate) fn load_window_state(app: &AppHandle) {
    let Some(state) = app.try_state::<ComposerWindowState>() else {
        return;
    };
    let loaded = composer_window_state_path(app).and_then(|path| read_saved_composer_size(&path));
    state.load(loaded);
}

/// Persists the latest resized composer dimensions if modified since last flush.
pub(crate) fn flush_window_state(app: &AppHandle) {
    let Some(state) = app.try_state::<ComposerWindowState>() else {
        return;
    };
    let Some(path) = composer_window_state_path(app) else {
        return;
    };
    state.flush_to_path(&path);
}

fn remembered_composer_size(app: &AppHandle) -> Option<SavedComposerSize> {
    app.try_state::<ComposerWindowState>()
        .and_then(|state| state.get())
}

/// Window acknowledgements and explicit quit attempts share one generation space.
#[derive(Default)]
pub(crate) struct Lifecycle {
    exiting: AtomicBool,
    control: Mutex<CloseControl>,
    /// Only worker threads take this lock. A cancelled attempt resumes sending
    /// before a later attempt pauses it, even when the first pause was delayed.
    coordinator: Mutex<()>,
}

#[derive(Default)]
struct CloseControl {
    pending: HashMap<String, u64>,
    quitting: Option<u64>,
    generation: u64,
    /// Windows that were visible when the current quit generation began and
    /// were hidden immediately so the exit feels instantaneous while cleanup
    /// finishes in the background. Restored if this quit is cancelled.
    hidden_on_quit: Vec<String>,
    /// Composer windows that have acknowledged close and entered the
    /// `CLOSE_SETTLE` teardown window prior to `WindowEvent::Destroyed`.
    /// Must never be re-shown by quit cancellation before `destroy()` runs.
    closing: HashSet<String>,
    /// Whether `save_main_window_state` already ran right before hiding the
    /// visible main window for the current quit generation.
    saved_main_state_on_quit: bool,
    /// Raw persisted main window state captured right after saving while still
    /// visible, restored on `RunEvent::Exit` to override `tauri-plugin-window-state`
    /// sampling the hidden window.
    saved_main_state_snapshot: Option<Vec<u8>>,
    /// Whether a user-initiated reopen arrived after quit became irreversible
    /// (or while an updater/storage restart was armed).
    relaunch_on_exit: bool,
    /// Bounded validated `mailto:` arguments received during irreversible exit,
    /// forwarded to the relaunched process.
    relaunch_mailto: Vec<String>,
}

struct CancelledClose {
    request: CloseRequest,
    was_quit: bool,
    hidden_windows: Vec<String>,
    pending_mailto: Vec<String>,
}

impl CloseControl {
    fn take_cancelled_quit(&mut self, generation: u64) -> CancelledClose {
        self.pending.clear();
        self.saved_main_state_on_quit = false;
        self.saved_main_state_snapshot = None;
        self.relaunch_on_exit = false;
        let hidden_windows = std::mem::take(&mut self.hidden_on_quit);
        let pending_mailto = std::mem::take(&mut self.relaunch_mailto);
        CancelledClose {
            request: CloseRequest { generation },
            was_quit: true,
            hidden_windows,
            pending_mailto,
        }
    }
}

/// Result of handling an explicit user reopen (single-instance launch, Dock
/// reopen, tray open, notification click, or `mailto:`) while the host may be
/// quitting or exiting in the background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReopenOutcome {
    /// No quit or exit is active; caller should proceed with normal activation.
    NotQuitting,
    /// A cancellable quit was cancelled and previously hidden windows restored.
    CancelledQuit,
    /// Irreversible exit (or an armed updater/storage restart) is in progress;
    /// relaunch-on-exit has been armed and caller must not activate the dying
    /// instance.
    RelaunchArmed,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CloseRequest {
    generation: u64,
}

impl Lifecycle {
    fn begin_close(&self, label: &str) -> Option<u64> {
        let mut control = self.control.lock().ok()?;
        if control.quitting.is_some() {
            return None;
        }
        if let Some(generation) = control.pending.get(label) {
            return Some(*generation);
        }
        control.generation += 1;
        let generation = control.generation;
        control.pending.insert(label.to_owned(), generation);
        Some(generation)
    }

    fn begin_quit(&self, labels: impl IntoIterator<Item = String>) -> Option<u64> {
        let mut control = self.control.lock().ok()?;
        if self.exiting.load(Ordering::SeqCst) || control.quitting.is_some() {
            return None;
        }
        control.generation += 1;
        let generation = control.generation;
        control.quitting = Some(generation);
        control.hidden_on_quit.clear();
        control.saved_main_state_on_quit = false;
        control.saved_main_state_snapshot = None;
        control.relaunch_on_exit = false;
        control.relaunch_mailto.clear();
        control.pending = labels
            .into_iter()
            .map(|label| (label, generation))
            .collect();
        Some(generation)
    }

    fn record_hidden_for_quit(
        &self,
        generation: u64,
        labels: Vec<String>,
        saved_main_state: bool,
        main_state_snapshot: Option<Vec<u8>>,
    ) -> bool {
        let Ok(mut control) = self.control.lock() else {
            return false;
        };
        if control.quitting != Some(generation) {
            return false;
        }
        let closing = &control.closing;
        control.hidden_on_quit = labels
            .into_iter()
            .filter(|label| !closing.contains(label))
            .collect();
        control.saved_main_state_on_quit = saved_main_state;
        control.saved_main_state_snapshot = main_state_snapshot;
        true
    }

    fn saved_main_state_on_quit(&self) -> bool {
        self.control
            .lock()
            .is_ok_and(|control| control.saved_main_state_on_quit)
    }

    fn take_saved_main_state_snapshot(&self) -> Option<Vec<u8>> {
        self.control.lock().ok()?.saved_main_state_snapshot.take()
    }

    fn mark_closing(&self, label: &str) {
        if let Ok(mut control) = self.control.lock() {
            control.hidden_on_quit.retain(|hidden| hidden != label);
            control.closing.insert(label.to_owned());
        }
    }

    fn is_closing(&self, label: &str) -> bool {
        self.control
            .lock()
            .is_ok_and(|control| control.closing.contains(label))
    }

    #[cfg(test)]
    fn is_pending(&self, label: &str, generation: u64) -> bool {
        self.control
            .lock()
            .is_ok_and(|control| control.pending.get(label) == Some(&generation))
    }

    fn accepts_close(&self, label: &str, generation: Option<u64>, force: bool) -> bool {
        if force {
            return true;
        }
        self.control.lock().is_ok_and(|control| match generation {
            Some(generation) => control.pending.get(label) == Some(&generation),
            None => !control.pending.contains_key(label),
        })
    }

    fn current_quit(&self) -> Option<u64> {
        self.control
            .lock()
            .ok()
            .and_then(|control| control.quitting)
    }

    fn cancel(&self, request: Option<(&str, u64)>) -> Option<CancelledClose> {
        let mut control = self.control.lock().ok()?;
        if self.exiting.load(Ordering::SeqCst) {
            return None;
        }
        if let Some((label, generation)) = request {
            if control.pending.get(label) != Some(&generation) {
                return None;
            }
            if control.quitting.is_none() {
                control.pending.remove(label);
                return Some(CancelledClose {
                    request: CloseRequest { generation },
                    was_quit: false,
                    hidden_windows: Vec::new(),
                    pending_mailto: Vec::new(),
                });
            }
        }
        let generation = control.quitting.take()?;
        Some(control.take_cancelled_quit(generation))
    }

    fn cancel_generation(&self, generation: u64) -> Option<CancelledClose> {
        let mut control = self.control.lock().ok()?;
        if self.exiting.load(Ordering::SeqCst) || control.quitting != Some(generation) {
            return None;
        }
        control.quitting = None;
        Some(control.take_cancelled_quit(generation))
    }

    fn reopen_during_quit(
        &self,
        armed_restart: bool,
        mailto_urls: &[String],
    ) -> (ReopenOutcome, Option<CancelledClose>) {
        let Ok(mut control) = self.control.lock() else {
            return (ReopenOutcome::NotQuitting, None);
        };
        let exiting = self.exiting.load(Ordering::SeqCst);
        if control.quitting.is_none() && !exiting {
            return (ReopenOutcome::NotQuitting, None);
        }
        if exiting || armed_restart {
            control.relaunch_on_exit = true;
            for url in mailto_urls {
                if control.relaunch_mailto.len() >= crate::mailto::MAX_MAILTO_URLS {
                    break;
                }
                control.relaunch_mailto.push(url.clone());
            }
            return (ReopenOutcome::RelaunchArmed, None);
        }
        let Some(generation) = control.quitting.take() else {
            return (ReopenOutcome::NotQuitting, None);
        };
        (
            ReopenOutcome::CancelledQuit,
            Some(control.take_cancelled_quit(generation)),
        )
    }

    fn take_relaunch_on_exit(&self) -> Option<Vec<String>> {
        let mut control = self.control.lock().ok()?;
        if !control.relaunch_on_exit {
            return None;
        }
        control.relaunch_on_exit = false;
        Some(std::mem::take(&mut control.relaunch_mailto))
    }

    fn finish(&self, label: &str) {
        if let Ok(mut control) = self.control.lock() {
            control.pending.remove(label);
            control.hidden_on_quit.retain(|hidden| hidden != label);
            control.closing.remove(label);
        }
    }

    fn confirm_main(&self, generation: u64) -> Result<(), AppError> {
        let mut control = self
            .control
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if control.quitting != Some(generation)
            || control.pending.get(MAIN_WINDOW) != Some(&generation)
        {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        control.pending.remove(MAIN_WINDOW);
        Ok(())
    }

    fn complete_quit(&self, generation: u64) -> bool {
        let Ok(control) = self.control.lock() else {
            return false;
        };
        if control.quitting != Some(generation) || !control.pending.is_empty() {
            return false;
        }
        self.exiting.store(true, Ordering::SeqCst);
        true
    }
}

// ---------------------------------------------------------------- events

/// Windows that should hear a change: always main, plus the composer of the
/// affected draft.
pub(crate) fn event_labels(draft_id: Option<&str>) -> Vec<String> {
    let mut labels = vec![MAIN_WINDOW.to_owned()];
    if let Some(id) = draft_id.and_then(parse_draft_id) {
        labels.push(composer_label(&id));
    }
    labels
}

fn emit_to_labels<S: Serialize + Clone>(
    app: &AppHandle,
    event: &str,
    draft_id: Option<&str>,
    payload: &S,
) {
    for label in event_labels(draft_id) {
        let _ = app.emit_to(EventTarget::webview_window(label), event, payload.clone());
    }
}

pub(crate) fn emit_outbox(app: &AppHandle, event: &str, change: &OutboxChanged) {
    emit_to_labels(app, event, change.draft_id.as_deref(), change);
}

pub(crate) fn emit_draft(app: &AppHandle, event: &str, change: &DraftChanged) {
    emit_to_labels(app, event, Some(&change.draft_id), change);
}

fn account_event_target(label: &str, url: &tauri::Url) -> bool {
    WindowKind::parse(label).is_some() && window_access::url_allowed(url)
}

pub(crate) fn emit_account_removed(app: &AppHandle, event: &str, removed: &AccountRemoval) {
    for (label, window) in app.webview_windows() {
        if window
            .url()
            .is_ok_and(|url| account_event_target(&label, &url))
        {
            let _ = app.emit_to(EventTarget::webview_window(label), event, removed.clone());
        }
    }
}

// --------------------------------------------------------------- commands

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FocusArgs {
    draft_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InlineArgs {
    draft_id: Option<String>,
}

/// The draft the main window's inline composer shows, as the main window last
/// reported it. Agents treat it like a draft with its own composer window.
#[derive(Default)]
pub(crate) struct InlineComposerDraft(Mutex<Option<uuid::Uuid>>);

impl InlineComposerDraft {
    pub(crate) fn get(&self) -> Option<uuid::Uuid> {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn set(&self, draft: Option<uuid::Uuid>) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = draft;
    }

    pub(crate) fn clear(&self) {
        self.set(None);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OpenArgs {
    draft_id: String,
    /// The draft was just created for this window (写邮件 / 回复 / 转发), so
    /// closing without saving deletes it. Absent when reopened from a list.
    #[serde(default)]
    fresh: bool,
    /// Optional unconfirmed scheduled send time carried when popping out an inline composer.
    #[serde(default)]
    scheduled_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseArgs {
    /// Account removal has already deleted the draft and may bypass an outstanding close.
    force: bool,
    #[serde(default)]
    generation: Option<u64>,
}

desktop_rpc_commands!(
    drafts_create,
    drafts_create_from,
    drafts_list,
    drafts_get,
    drafts_update,
    drafts_delete,
    outbox_queue_send,
    outbox_list,
    outbox_get,
    outbox_cancel,
    outbox_delete_failed,
    outbox_delete,
    outbox_send_now,
    outbox_retry_now,
    outbox_retry_sent_copy,
    outbox_resolve_unknown,
    outbox_remove_local_copy,
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareDraftBodyArgs {
    draft_id: String,
    expected_revision: u32,
}

#[tauri::command]
pub(crate) async fn drafts_prepare_body(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::body_protocol::PreparedBody>, ()> {
    let args = authorize(&window, "drafts_prepare_body")
        .and_then(|_| parse::<PrepareDraftBodyArgs>(request.body()));
    let result = async {
        let args = args?;
        protocol
            .prepare_draft(&state.core()?, args.draft_id, args.expected_revision)
            .await
    }
    .await;
    Ok(respond(result))
}

/// Opens the composer window of an existing draft, or focuses it. Async on
/// purpose: building a window from a synchronous command can deadlock on
/// Windows.
#[tauri::command]
pub(crate) async fn composer_open(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "composer_open").and_then(|_| {
        let args = parse::<OpenArgs>(request.body())?;
        let id = parse_draft_id(&args.draft_id).ok_or_else(|| AppError::validation("draftId"))?;
        let scheduled_at = match args
            .scheduled_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => {
                let parsed = chrono::DateTime::parse_from_rfc3339(raw)
                    .map_err(|_| AppError::validation("scheduledAt"))?
                    .with_timezone(&chrono::Utc);
                Some(parsed.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            }
            None => None,
        };
        Ok((id, args.fresh, scheduled_at))
    });
    let result = async {
        let (id, fresh, scheduled_at) = args?;
        open_checked_draft(&app, &state, id, fresh, None, scheduled_at.as_deref()).await
    }
    .await;
    Ok(respond(result))
}

/// Brings the draft's composer window forward if one is open; `false` when
/// none is, and nothing is created. The main window asks before editing a
/// draft in place, so one draft never has two editors.
#[tauri::command]
pub(crate) async fn composer_focus(
    window: WebviewWindow,
    app: AppHandle,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<bool>, ()> {
    let result = authorize(&window, "composer_focus").and_then(|_| {
        if is_quitting(&app) || is_exiting(&app) {
            return Ok(false);
        }
        let args = parse::<FocusArgs>(request.body())?;
        let id = parse_draft_id(&args.draft_id).ok_or_else(|| AppError::validation("draftId"))?;
        let label = composer_label(&id);
        if is_window_closing(&app, &label) {
            return Ok(false);
        }
        let Some(existing) = app.get_webview_window(&label) else {
            return Ok(false);
        };
        let _ = existing.unminimize();
        let _ = existing.show();
        existing
            .set_focus()
            .map(|()| true)
            .map_err(|_| AppError::new(ErrorCode::Internal))
    });
    Ok(respond(result))
}

/// Records which draft the inline composer shows (`null` when none), so agent
/// tools refuse to change or send it while it is being edited, as they do for a
/// composer window. Synchronous, so reports apply in the order they were made.
#[tauri::command]
pub(crate) fn composer_set_inline(
    window: WebviewWindow,
    inline: State<'_, InlineComposerDraft>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let result = authorize(&window, "composer_set_inline").and_then(|_| {
        let args = parse::<InlineArgs>(request.body())?;
        let draft = match args.draft_id {
            Some(id) => Some(parse_draft_id(&id).ok_or_else(|| AppError::validation("draftId"))?),
            None => None,
        };
        inline.set(draft);
        Ok(())
    });
    Ok(respond(result))
}

/// Opens an existing agent-selected draft without the new-draft cleanup flag.
/// The tool layer checks its grant first; check the account again after
/// scheduling on the desktop runtime, before constructing a window.
pub(crate) async fn open_agent_draft(
    app: &AppHandle,
    state: &DesktopState,
    account_id: String,
    draft_id: String,
) -> Result<(), AppError> {
    let id = parse_draft_id(&draft_id).ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
    open_checked_draft(app, state, id, false, Some(account_id), None).await
}

pub(crate) async fn open_checked_draft(
    app: &AppHandle,
    state: &DesktopState,
    id: uuid::Uuid,
    fresh: bool,
    expected_account: Option<String>,
    scheduled_at: Option<&str>,
) -> Result<(), AppError> {
    if is_quitting(app) || is_exiting(app) {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    let text = id.hyphenated().to_string();
    let subject = state
        .run(move |core| {
            let draft = core.get_draft(&text)?;
            if expected_account.is_some_and(|account| account != draft.account_id) {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            Ok(draft.subject)
        })
        .await
        .inspect_err(|error| {
            crate::diagnostics::record(
                app,
                mailx_core::diagnostics::DiagnosticEvent::ComposeOpenFailure {
                    stage: mailx_core::diagnostics::ComposeDiagnosticStage::OpenWindow,
                    code: error.code,
                },
            );
        })?;
    if is_quitting(app) || is_exiting(app) {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    open_composer(app, &id, fresh, &subject, scheduled_at).map_err(|_| {
        crate::diagnostics::record(
            app,
            mailx_core::diagnostics::DiagnosticEvent::ComposeOpenFailure {
                stage: mailx_core::diagnostics::ComposeDiagnosticStage::OpenWindow,
                code: ErrorCode::Internal,
            },
        );
        AppError::new(ErrorCode::Internal)
    })
}

/// Closes the calling composer window. The frontend has already flushed the
/// draft; `destroy` skips the close-request interception, which would
/// otherwise ask the page again.
#[tauri::command]
pub(crate) async fn composer_close(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args =
        authorize(&window, "composer_close").and_then(|_| parse::<CloseArgs>(request.body()));
    Ok(respond(args.and_then(|args| {
        if !window.app_handle().state::<Lifecycle>().accepts_close(
            window.label(),
            args.generation,
            args.force,
        ) {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        dismiss_composer(window)
    })))
}

/// Takes a closing composer off screen, then destroys it on a later turn.
///
/// `destroy` skips the close-request interception, so the page is not asked a
/// second time. Hiding comes first because macOS WebKit crashed when a webview
/// that was still the visible content of its window was torn down mid-refresh:
/// a display callback then read the scrolling tree of the freed page
/// (`ScrollingTree::takePendingScrollUpdates`). The wait empties the refresh
/// callbacks that were already queued before the page is destroyed.
fn dismiss_composer(window: WebviewWindow) -> Result<(), AppError> {
    let app = window.app_handle().clone();
    flush_window_state(&app);
    window
        .hide()
        .map_err(|_| AppError::new(ErrorCode::Internal))?;
    if let Some(lifecycle) = app.try_state::<Lifecycle>() {
        lifecycle.mark_closing(window.label());
    }
    #[cfg(target_os = "macos")]
    crate::tray::refresh(&app);
    let label = window.label().to_owned();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(CLOSE_SETTLE).await;
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.destroy();
        }
    });
    Ok(())
}

/// Cancels an ordinary window close or the matching whole-application quit.
#[tauri::command]
pub(crate) async fn composer_cancel_close(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "composer_cancel_close")
        .and_then(|_| parse::<CloseRequest>(request.body()));
    Ok(respond(args.map(|request| {
        let app = window.app_handle();
        if let Some(cancelled) = app
            .state::<Lifecycle>()
            .cancel(Some((window.label(), request.generation)))
        {
            let focus = cancelled.was_quit.then(|| window.label());
            close_cancelled(app, cancelled, focus);
        }
    })))
}

// ---------------------------------------------------------------- windows

/// Labels of the composer windows that are currently open.
pub(crate) fn composer_windows(app: &AppHandle) -> Vec<WebviewWindow> {
    app.webview_windows()
        .into_iter()
        .filter(|(label, _)| matches!(WindowKind::parse(label), Some(WindowKind::Composer(_))))
        .map(|(_, window)| window)
        .collect()
}

/// Top-left of the next composer in physical pixels: the middle of `anchor`
/// (the app window's outer position and size), moved one cascade step per
/// already-open composer so stacked windows stay distinguishable, and kept
/// inside `work_area` (the monitor's usable desktop area, excluding menu bars,
/// Docks and taskbars) when the middle would hang off it. The window is a
/// normal movable one, so this is only where it first appears.
/// `work_area` is `(position, size)`; `size` is the composer's physical size.
pub(crate) fn centered_position(
    anchor: ((i32, i32), (i32, i32)),
    step: i32,
    slot: usize,
    size: (i32, i32),
    work_area: Option<((i32, i32), (i32, i32))>,
) -> (i32, i32) {
    let ((anchor_x, anchor_y), (anchor_width, anchor_height)) = anchor;
    let offset = step.saturating_mul(i32::try_from(slot % CASCADE_SLOTS).unwrap_or(0));
    let mut x = anchor_x
        .saturating_add(anchor_width.saturating_sub(size.0) / 2)
        .saturating_add(offset);
    let mut y = anchor_y
        .saturating_add(anchor_height.saturating_sub(size.1) / 2)
        .saturating_add(offset);
    if let Some((origin, extent)) = work_area {
        // `max` last: a window larger than the work area starts at its corner.
        x = x
            .min(origin.0.saturating_add(extent.0).saturating_sub(size.0))
            .max(origin.0);
        y = y
            .min(origin.1.saturating_add(extent.1).saturating_sub(size.1))
            .max(origin.1);
    }
    (x, y)
}

/// Physical size of a new composer: the preferred size, reduced to leave a
/// margin inside `available` (the smaller of the app window and monitor work
/// area) but never below the window's minimum. All arguments are physical
/// pixels.
pub(crate) fn centered_size(
    available: (i32, i32),
    preferred: (i32, i32),
    minimum: (i32, i32),
    margin: i32,
) -> (i32, i32) {
    let fit = |extent: i32, want: i32, at_least: i32| {
        let room = extent.saturating_sub(margin.saturating_mul(2));
        want.min(room).max(at_least)
    };
    (
        fit(available.0, preferred.0, minimum.0),
        fit(available.1, preferred.1, minimum.1),
    )
}

/// Physical size of a new composer window.
///
/// When the user has never manually resized a composer window (`remembered` is
/// `None`), uses the default `760x680` logical size shrunk with `CENTER_MARGIN`
/// to fit inside the smaller of `app_size` and `work_area`. Once the user has
/// saved a custom size (`remembered` is `Some`), preserves that size without
/// shrinking it to `app_size` and clamps only to `work_area` and the window's
/// minimum dimensions.
pub(crate) fn composer_physical_size(
    app_size: Option<(i32, i32)>,
    work_area: Option<(i32, i32)>,
    scale: f64,
    remembered: Option<SavedComposerSize>,
) -> (i32, i32) {
    let min_phys = (
        (MIN_WIDTH * scale).round() as i32,
        (MIN_HEIGHT * scale).round() as i32,
    );
    match remembered {
        None => {
            let preferred = (
                (WINDOW_WIDTH * scale).round() as i32,
                (WINDOW_HEIGHT * scale).round() as i32,
            );
            let margin = (CENTER_MARGIN * scale).round() as i32;
            let available = match (app_size, work_area) {
                (Some(app), Some(work)) => Some((app.0.min(work.0), app.1.min(work.1))),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            };
            match available {
                Some(avail) => centered_size(avail, preferred, min_phys, margin),
                None => preferred,
            }
        }
        Some(saved) => {
            let want = (
                (saved.width * scale).round() as i32,
                (saved.height * scale).round() as i32,
            );
            match work_area {
                Some(extent) => (
                    want.0.min(extent.0).max(min_phys.0),
                    want.1.min(extent.1).max(min_phys.1),
                ),
                None => (want.0.max(min_phys.0), want.1.max(min_phys.1)),
            }
        }
    }
}

/// Page of a composer window; `fresh` marks a draft created for it.
fn composer_url(draft_id: &uuid::Uuid, fresh: bool, scheduled_at: Option<&str>) -> String {
    let mut url = format!("index.html?composer={}", draft_id.hyphenated());
    if fresh {
        url.push_str("&fresh=1");
    }
    if let Some(at) = scheduled_at {
        url.push_str("&scheduledAt=");
        url.push_str(&at.replace(':', "%3A"));
    }
    url
}

pub(crate) fn composer_title(app: &AppHandle, subject: &str) -> String {
    let subject = subject.trim();
    if !subject.is_empty() {
        return subject.to_owned();
    }
    app.try_state::<DesktopState>()
        .and_then(|state| state.notification_settings().map(|(_, locale)| locale))
        .unwrap_or_else(crate::locale::system_locale)
        .new_mail_title()
        .to_owned()
}

fn open_composer(
    app: &AppHandle,
    draft_id: &uuid::Uuid,
    fresh: bool,
    subject: &str,
    scheduled_at: Option<&str>,
) -> tauri::Result<()> {
    if is_quitting(app) || is_exiting(app) {
        return Err(tauri::Error::WindowNotFound);
    }
    let label = composer_label(draft_id);
    if is_window_closing(app, &label) {
        return Err(tauri::Error::WindowNotFound);
    }
    if let Some(existing) = app.get_webview_window(&label) {
        let _ = existing.unminimize();
        let _ = existing.show();
        #[cfg(target_os = "macos")]
        crate::tray::refresh(app);
        return existing.set_focus();
    }
    let slot = composer_windows(app).len();
    let navigation_app = app.clone();
    let url = composer_url(draft_id, fresh, scheduled_at);
    let placed = placement(app, slot);
    let builder = window_chrome::apply_portable_webview_data_dir(
        app,
        window_chrome::style_builder(
            app,
            &label,
            WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
                .title(composer_title(app, subject))
                .inner_size(placed.size.0, placed.size.1)
                .min_inner_size(MIN_WIDTH, MIN_HEIGHT)
                .visible(false)
                // Nothing may navigate a composer away from the app page; its
                // links are plain text and never opened from here.
                .on_navigation(move |url| {
                    window_access::url_allowed(url)
                        && crate::body_protocol::navigation(&navigation_app, url)
                }),
        ),
    );
    let builder = match placed.position {
        Some((x, y)) => builder.position(x, y),
        None => builder.center(),
    };
    let window = builder.build()?;
    if is_quitting(app) || is_exiting(app) {
        let _ = window.destroy();
        return Err(tauri::Error::WindowNotFound);
    }
    let current_icon = crate::app_icon::current(app);
    if current_icon == mailx_core::AppIcon::Light {
        crate::app_icon::apply_to_window(&window, current_icon);
    }
    window_chrome::watch_state(&window);
    watch_composer_size(&window, placed.size);
    watch_close(&window);
    window.show()?;
    #[cfg(target_os = "macos")]
    crate::tray::refresh(app);
    crate::app_menu::windows_changed(app);
    window.set_focus()
}

fn should_center_on_main(visible: bool, minimized: bool) -> bool {
    visible && !minimized
}

/// Where the next composer window first appears, in logical pixels.
struct Placement {
    size: (f64, f64),
    position: Option<(f64, f64)>,
}

/// Logical size and position for the next composer: uses the user's last
/// resized logical size (clamped only to the monitor work area and minimum
/// dimensions) or falls back to the default size shrunk to fit inside the main
/// window and monitor work area. Position starts at the middle of the main
/// window's outer rectangle, cascades per open composer, and stays inside the
/// monitor's usable work area. `position` is `None` when the main window cannot
/// anchor it (hidden, minimised, or released to the background); the platform
/// then centres the window on the screen.
fn placement(app: &AppHandle, slot: usize) -> Placement {
    let remembered = remembered_composer_size(app);
    let fallback = || {
        // `position: None` lets the platform center the window on the primary
        // monitor, so clamp against the primary monitor's work area first.
        let monitor = app.primary_monitor().ok().flatten().or_else(|| {
            app.get_webview_window(MAIN_WINDOW)
                .and_then(|main| main.current_monitor().ok().flatten())
        });
        if let Some(monitor) = monitor {
            let scale = monitor.scale_factor();
            if scale.is_finite() && scale > 0.0 {
                let area = monitor.work_area();
                let extent = (
                    i32::try_from(area.size.width).unwrap_or(i32::MAX),
                    i32::try_from(area.size.height).unwrap_or(i32::MAX),
                );
                let size = composer_physical_size(None, Some(extent), scale, remembered);
                return Placement {
                    size: (f64::from(size.0) / scale, f64::from(size.1) / scale),
                    position: None,
                };
            }
        }
        Placement {
            size: remembered.map_or((WINDOW_WIDTH, WINDOW_HEIGHT), |s| (s.width, s.height)),
            position: None,
        }
    };
    let Some(main) = app.get_webview_window(MAIN_WINDOW) else {
        return fallback();
    };
    if !should_center_on_main(
        main.is_visible().unwrap_or(false),
        main.is_minimized().unwrap_or(false),
    ) {
        return fallback();
    }
    let Ok(scale) = main.scale_factor() else {
        return fallback();
    };
    if !(scale.is_finite() && scale > 0.0) {
        return fallback();
    }
    let (Ok(origin), Ok(outer)) = (main.outer_position(), main.outer_size()) else {
        return fallback();
    };
    let app_size = (
        i32::try_from(outer.width).unwrap_or(i32::MAX),
        i32::try_from(outer.height).unwrap_or(i32::MAX),
    );
    let work_area = main.current_monitor().ok().flatten().map(|monitor| {
        let area = monitor.work_area();
        (
            (area.position.x, area.position.y),
            (
                i32::try_from(area.size.width).unwrap_or(i32::MAX),
                i32::try_from(area.size.height).unwrap_or(i32::MAX),
            ),
        )
    });
    let size = composer_physical_size(Some(app_size), work_area.map(|(_, e)| e), scale, remembered);
    let step = (CASCADE_STEP * scale).round() as i32;
    let (x, y) = centered_position(
        ((origin.x, origin.y), app_size),
        step,
        slot,
        size,
        work_area,
    );
    Placement {
        size: (f64::from(size.0) / scale, f64::from(size.1) / scale),
        position: Some((f64::from(x) / scale, f64::from(y) / scale)),
    }
}

/// Records normal user-driven resizes of a composer window in memory; disk
/// writes happen on composer close/destroy and app exit so drag-resizing stays
/// lock-free of disk I/O.
fn watch_composer_size(window: &WebviewWindow, initial_logical: (f64, f64)) {
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    let tracker = Mutex::new(ComposerResizeTracker::new(initial_logical));
    window.on_window_event(move |event| {
        let WindowEvent::Resized(size) = event else {
            return;
        };
        let Some(window) = app.get_webview_window(&label) else {
            return;
        };
        let Ok(scale) = window.scale_factor() else {
            return;
        };
        let minimized = window.is_minimized().unwrap_or(false);
        let maximized = window.is_maximized().unwrap_or(false);
        let fullscreen = window.is_fullscreen().unwrap_or(false);
        let next = {
            let mut guard = tracker
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.record(
                (size.width, size.height),
                scale,
                minimized,
                maximized,
                fullscreen,
            )
        };
        if let Some(saved) = next
            && let Some(state) = app.try_state::<ComposerWindowState>()
        {
            state.record(saved);
        }
    });
}

/// Installs close handling on a window: composers hand the close to their
/// page first; the main window follows its own background/quit preference.
pub(crate) fn watch_close(window: &WebviewWindow) {
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    let Some(kind) = WindowKind::parse(&label) else {
        return;
    };
    window.on_window_event(move |event| match (event, kind) {
        (WindowEvent::CloseRequested { api, .. }, WindowKind::Main) => {
            if !is_exiting(&app) && !crate::lifecycle::close_without_page(&app) {
                api.prevent_close();
                crate::lifecycle::close_main_requested(&app);
            }
        }
        (WindowEvent::CloseRequested { api, .. }, WindowKind::Composer(_)) => {
            api.prevent_close();
            composer_close_requested(&app, &label);
        }
        // The main window's inline composer takes drops as well as composer windows.
        (WindowEvent::DragDrop(drop), _) => {
            crate::compose_files::on_drag_drop(&app, &label, drop);
        }
        (WindowEvent::Destroyed, WindowKind::Main) => {
            if let Some(lifecycle) = app.try_state::<Lifecycle>() {
                lifecycle.finish(MAIN_WINDOW);
            }
            if !is_quitting(&app)
                && crate::lifecycle::is_main_released(&app)
                && app.webview_windows().is_empty()
            {
                crate::lifecycle::expect_window_empty_exit(&app);
            }
            crate::lifecycle::finish_main_destroy(&app);
        }
        (WindowEvent::Destroyed, WindowKind::Composer(_)) => {
            flush_window_state(&app);
            #[cfg(target_os = "macos")]
            crate::tray::refresh(&app);
            if let Some(dropped) = app.try_state::<crate::compose_files::DroppedFiles>() {
                dropped.forget(&label);
            }
            if let Some(lifecycle) = app.try_state::<Lifecycle>() {
                lifecycle.finish(&label);
            }
            if !is_quitting(&app)
                && crate::lifecycle::is_main_released(&app)
                && app.webview_windows().is_empty()
            {
                crate::lifecycle::expect_window_empty_exit(&app);
            }
        }
        _ => {}
    });
}

fn composer_close_requested(app: &AppHandle, label: &str) {
    let Some(lifecycle) = app.try_state::<Lifecycle>() else {
        return;
    };
    let Some(generation) = lifecycle.begin_close(label) else {
        return;
    };
    let _ = app.emit_to(
        EventTarget::webview_window(label),
        CLOSE_REQUESTED_EVENT,
        CloseRequest { generation },
    );
}

pub(crate) fn is_exiting(app: &AppHandle) -> bool {
    app.try_state::<Lifecycle>()
        .is_some_and(|state| state.exiting.load(Ordering::SeqCst))
}

pub(crate) fn is_quitting(app: &AppHandle) -> bool {
    app.try_state::<Lifecycle>()
        .is_some_and(|state| state.current_quit().is_some())
}

pub(crate) fn quit_generation(app: &AppHandle) -> Option<u64> {
    app.try_state::<Lifecycle>()
        .and_then(|state| state.current_quit())
}

pub(crate) fn confirm_main_quit(app: &AppHandle, generation: u64) -> Result<(), AppError> {
    app.state::<Lifecycle>().confirm_main(generation)
}

pub(crate) fn cancel_quit_generation(app: &AppHandle, generation: u64) {
    if let Some(state) = app.try_state::<Lifecycle>()
        && let Some(cancelled) = state.cancel_generation(generation)
    {
        close_cancelled(app, cancelled, Some(MAIN_WINDOW));
    }
}

fn hide_windows_for_quit(app: &AppHandle, generation: u64) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(lifecycle) = handle.try_state::<Lifecycle>() else {
            return;
        };
        let mut visible_labels = Vec::new();
        let mut main_visible = false;
        let mut main_exists = false;
        #[cfg(target_os = "macos")]
        let mut any_minimized = false;
        for (label, window) in handle.webview_windows() {
            if WindowKind::parse(&label).is_none()
                && !label.starts_with(crate::print::PRINT_WINDOW_PREFIX)
            {
                continue;
            }
            if label == MAIN_WINDOW {
                main_exists = true;
            }
            if window.is_visible().unwrap_or(false) {
                if label == MAIN_WINDOW {
                    main_visible = true;
                }
                visible_labels.push(label);
            }
            #[cfg(target_os = "macos")]
            if !window.is_visible().unwrap_or(false) && window.is_minimized().unwrap_or(false) {
                any_minimized = true;
            }
        }
        // Save and snapshot the visible main window state before hiding it so
        // `RunEvent::Exit` can restore the pre-hide snapshot after
        // `tauri-plugin-window-state`'s exit hook runs against the hidden window.
        // If `main` already exists in a hidden state (e.g., closed to tray or
        // started hidden), snapshot the already-persisted pre-hide file so
        // `tauri-plugin-window-state`'s exit hook cannot overwrite it either.
        let (saved_main_state, main_state_snapshot) = if main_visible {
            window_chrome::save_main_window_state(&handle);
            (
                true,
                window_chrome::read_main_window_state_snapshot(&handle),
            )
        } else if main_exists {
            let existing = window_chrome::read_main_window_state_snapshot(&handle);
            (existing.is_some(), existing)
        } else {
            (false, None)
        };
        // Record the windows to restore before releasing the lock and hiding
        // them: any concurrent cancellation either runs before this lock (in
        // which case `record_hidden_for_quit` returns false and nothing is
        // hidden) or after (taking the recorded list and queueing restoration
        // onto the main thread strictly after this closure returns).
        if !lifecycle.record_hidden_for_quit(
            generation,
            visible_labels.clone(),
            saved_main_state,
            main_state_snapshot,
        ) {
            return;
        }
        flush_window_state(&handle);
        for label in &visible_labels {
            if let Some(window) = handle.get_webview_window(label) {
                let _ = window.hide();
            }
        }
        #[cfg(target_os = "macos")]
        if !visible_labels.is_empty() || any_minimized {
            let _ = handle.hide();
        }
        window_chrome::refresh_activity(&handle);
    });
}

fn restore_windows_after_cancel(
    app: &AppHandle,
    hidden_windows: Vec<String>,
    focus_label: Option<String>,
) {
    if hidden_windows.is_empty() && focus_label.is_none() {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if is_quitting(&handle) || is_exiting(&handle) {
            return;
        }
        let is_closing = |label: &str| {
            handle
                .try_state::<Lifecycle>()
                .is_some_and(|lifecycle| lifecycle.is_closing(label))
        };
        #[cfg(target_os = "macos")]
        {
            if focus_label.as_deref() == Some(MAIN_WINDOW)
                || hidden_windows.iter().any(|label| label == MAIN_WINDOW)
            {
                crate::tray::foreground(&handle);
            }
            let _ = handle.show();
        }
        let mut showed_main = false;
        for label in &hidden_windows {
            if focus_label.as_deref() == Some(label.as_str()) || is_closing(label) {
                continue;
            }
            if let Some(window) = handle.get_webview_window(label) {
                let _ = window.show();
                if label == MAIN_WINDOW {
                    showed_main = true;
                }
            }
        }
        if showed_main {
            crate::tray::stop_flashing(&handle);
            crate::badge::reapply(&handle);
        }
        if let Some(label) = focus_label.as_deref()
            && !is_closing(label)
        {
            if label == MAIN_WINDOW {
                window_chrome::focus_main_window(&handle);
            } else if let Some(window) = handle.get_webview_window(label) {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }
        #[cfg(target_os = "macos")]
        crate::tray::refresh(&handle);
        window_chrome::refresh_activity(&handle);
    });
}

fn close_cancelled(app: &AppHandle, cancelled: CancelledClose, focus_label: Option<&str>) {
    let _ = app.emit(CLOSE_CANCELLED_EVENT, cancelled.request);
    if !cancelled.was_quit {
        return;
    }
    crate::updater::cancel_restart(app);
    crate::storage_location::cancel_armed_transition(app);
    crate::lifecycle::publish(app);
    restore_windows_after_cancel(
        app,
        cancelled.hidden_windows,
        focus_label.map(str::to_owned),
    );
    if !cancelled.pending_mailto.is_empty() {
        crate::mailto::enqueue_or_dispatch(app, cancelled.pending_mailto);
    }
}

pub(crate) fn cancel_quit(app: &AppHandle) {
    if let Some(state) = app.try_state::<Lifecycle>()
        && let Some(cancelled) = state.cancel(None)
    {
        close_cancelled(app, cancelled, Some(MAIN_WINDOW));
    }
}

/// Handles an explicit user reopen (second launch, Dock reopen, tray open,
/// notification click, or `mailto:`) when a background quit or exit may be in
/// progress.
pub(crate) fn handle_reopen_during_quit(app: &AppHandle, mailto_urls: &[String]) -> ReopenOutcome {
    let Some(state) = app.try_state::<Lifecycle>() else {
        return ReopenOutcome::NotQuitting;
    };
    let armed_restart =
        crate::updater::is_restart_armed(app) || crate::storage_location::is_transition_armed(app);
    let (outcome, cancelled) = state.reopen_during_quit(armed_restart, mailto_urls);
    if let Some(cancelled) = cancelled {
        close_cancelled(app, cancelled, None);
    }
    outcome
}

pub(crate) fn saved_main_state_on_quit(app: &AppHandle) -> bool {
    app.try_state::<Lifecycle>()
        .is_some_and(|state| state.saved_main_state_on_quit())
}

pub(crate) fn take_saved_main_state_snapshot(app: &AppHandle) -> Option<Vec<u8>> {
    app.try_state::<Lifecycle>()
        .and_then(|state| state.take_saved_main_state_snapshot())
}

pub(crate) fn mark_window_closing(app: &AppHandle, label: &str) {
    if let Some(state) = app.try_state::<Lifecycle>() {
        state.mark_closing(label);
    }
}

pub(crate) fn finish_window_closing(app: &AppHandle, label: &str) {
    if let Some(state) = app.try_state::<Lifecycle>() {
        state.finish(label);
    }
}

pub(crate) fn is_window_closing(app: &AppHandle, label: &str) -> bool {
    app.try_state::<Lifecycle>()
        .is_some_and(|state| state.is_closing(label))
}

pub(crate) fn take_relaunch_on_exit(app: &AppHandle) -> Option<Vec<String>> {
    app.try_state::<Lifecycle>()
        .and_then(|state| state.take_relaunch_on_exit())
}

/// An explicit quit hides visible windows immediately, saves composers, and
/// lets active SMTP transactions finish in the background. No ordinary window
/// close enters this path. A cancelled/expired generation cannot close a window
/// or terminate a subsequent session.
pub(crate) fn request_quit(app: &AppHandle) {
    let _ = try_request_quit(app);
}

/// Same as [`request_quit`], returning `true` when a new quit sequence was
/// started or `false` if a quit was already in progress / lifecycle unavailable.
pub(crate) fn try_request_quit(app: &AppHandle) -> bool {
    let Some(lifecycle) = app.try_state::<Lifecycle>() else {
        return false;
    };
    let composers = composer_windows(app);
    let labels = composers
        .iter()
        .map(|window| window.label().to_owned())
        .chain(
            (app.get_webview_window(MAIN_WINDOW).is_some() && crate::lifecycle::main_ready(app))
                .then(|| MAIN_WINDOW.to_owned()),
        );
    let Some(generation) = lifecycle.begin_quit(labels) else {
        return false;
    };
    hide_windows_for_quit(app, generation);
    crate::lifecycle::publish(app);
    for window in &composers {
        let _ = app.emit_to(
            EventTarget::webview_window(window.label()),
            APP_CLOSING_EVENT,
            CloseRequest { generation },
        );
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let lifecycle = app.state::<Lifecycle>();
        let _coordinator = lifecycle
            .coordinator
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if lifecycle.current_quit() != Some(generation) {
            return;
        }
        let core = app
            .try_state::<DesktopState>()
            .and_then(|state| state.core().ok());
        if let Some(core) = &core {
            core.begin_shutdown();
        }
        let deadline = std::time::Instant::now() + QUIT_WAIT_LIMIT;
        loop {
            if lifecycle.current_quit() != Some(generation) {
                if let Some(core) = &core {
                    core.cancel_shutdown();
                }
                return;
            }
            if composer_windows(&app).is_empty()
                && core.as_ref().is_none_or(|core| core.shutdown_idle())
                && lifecycle.complete_quit(generation)
            {
                crate::print::close_all_print_windows(&app);
                if let Some(core) = &core {
                    // This coordinator runs on a dedicated OS thread. Keep
                    // the async runtime alive until pending E2EE sync and OAuth
                    // refresh writes settle.
                    tauri::async_runtime::block_on(
                        core.flush_e2ee_sync_on_exit(Duration::from_secs(3)),
                    );
                    if tauri::async_runtime::block_on(core.settle_oauth_authorizations()).is_err() {
                        eprintln!("OAuth credential persistence did not settle before exit.");
                    }
                }
                app.exit(0);
                return;
            }
            if std::time::Instant::now() >= deadline {
                if let Some(cancelled) = lifecycle.cancel_generation(generation) {
                    close_cancelled(&app, cancelled, Some(MAIN_WINDOW));
                    crate::lifecycle::quit_timed_out(&app);
                }
                if let Some(core) = &core {
                    core.cancel_shutdown();
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tauri::ipc::InvokeBody;

    #[test]
    fn account_removal_targets_only_trusted_main_and_composers() {
        let app = tauri::Url::parse("tauri://localhost/index.html").unwrap();
        let external = tauri::Url::parse("https://mail.example.test").unwrap();
        let composer = composer_label(&uuid::Uuid::new_v4());
        for label in [MAIN_WINDOW, composer.as_str()] {
            assert!(account_event_target(label, &app));
            assert!(!account_event_target(label, &external));
        }
        assert!(!account_event_target("composer-invalid", &app));
        assert!(!account_event_target("body", &app));
    }

    #[test]
    fn events_go_to_main_and_the_affected_composer_only() {
        let id = uuid::Uuid::new_v4();
        let text = id.hyphenated().to_string();
        assert_eq!(
            event_labels(Some(&text)),
            vec!["main".to_owned(), format!("composer-{text}")]
        );
        assert_eq!(event_labels(None), vec!["main".to_owned()]);
        for bad in ["", "x", "composer-x", &text.to_uppercase()] {
            assert_eq!(event_labels(Some(bad)), vec!["main".to_owned()]);
        }
    }

    #[test]
    fn the_fresh_flag_is_carried_in_the_page_url_only_when_set() {
        let id = uuid::Uuid::new_v4();
        let text = id.hyphenated().to_string();
        assert_eq!(
            composer_url(&id, false, None),
            format!("index.html?composer={text}")
        );
        assert_eq!(
            composer_url(&id, true, None),
            format!("index.html?composer={text}&fresh=1")
        );
        assert_eq!(
            composer_url(&id, false, Some("2026-12-20T09:00:00.000Z")),
            format!("index.html?composer={text}&scheduledAt=2026-12-20T09%3A00%3A00.000Z")
        );
    }

    #[test]
    fn each_composer_opens_centred_on_the_app_window_and_later_ones_cascade() {
        // A 1180x800 app window at scale 2 is 2360x1600 physical; the
        // 760x680 composer is 1520x1360.
        let anchor = ((100, 200), (2360, 1600));
        let size = (1520, 1360);
        let screen = Some(((0, 0), (5120, 2880)));
        // Slot 0 sits exactly in the middle: 100 + (2360 - 1520) / 2 = 520,
        // 200 + (1600 - 1360) / 2 = 320.
        assert_eq!(centered_position(anchor, 64, 0, size, screen), (520, 320));
        // The next composer steps away from that middle, then the slots wrap.
        assert_eq!(centered_position(anchor, 64, 1, size, screen), (584, 384));
        assert_eq!(
            centered_position(anchor, 64, CASCADE_SLOTS, size, screen),
            (520, 320)
        );
        // Without a monitor the middle is used as is.
        assert_eq!(centered_position(anchor, 64, 0, size, None), (520, 320));
    }

    #[test]
    fn a_composer_centred_on_the_app_window_stays_inside_the_monitor() {
        let size = (1520, 1360);
        // The app window hangs off the bottom-right of a 2560x1600 monitor:
        // its middle would put the composer there too, so it is pulled back.
        let screen = Some(((0, 0), (2560, 1600)));
        assert_eq!(
            centered_position(((2400, 1500), (2360, 1600)), 64, 0, size, screen),
            (2560 - 1520, 1600 - 1360)
        );
        // A second monitor to the left (negative origin).
        let left = Some(((-1920, 0), (1920, 1080)));
        let (x, y) = centered_position(((-100, 50), (2360, 1600)), 64, 0, size, left);
        // Pulled back to the right edge (0 - 1520), and to the top because
        // the window is taller than this monitor.
        assert_eq!((x, y), (-1520, 0));
        // Never left or above the monitor's own corner.
        let (x, y) = centered_position(((-5000, -5000), (2360, 1600)), 64, 0, size, screen);
        assert_eq!((x, y), (0, 0));
        // A work area inset by a top menu bar (y = 50) and bottom Dock / taskbar
        // keeps both top and bottom edges inside the usable area.
        let work_area = Some(((0, 50), (2560, 1440)));
        assert_eq!(
            centered_position(((100, 0), (2360, 1400)), 64, 0, size, work_area),
            (520, 50)
        );
        assert_eq!(
            centered_position(((100, 200), (2360, 1400)), 64, 3, size, work_area),
            (712, 50 + 1440 - 1360)
        );
    }

    #[test]
    fn a_composer_keeps_its_preferred_size_inside_a_roomy_app_window() {
        // Default 1180x800 app window at scale 2, 24 logical px margin each side.
        assert_eq!(
            centered_size((2360, 1600), (1520, 1360), (1040, 840), 48),
            (1520, 1360)
        );
        // At scale 1 the preferred size is the 760x680 logical size.
        assert_eq!(
            centered_size((1180, 800), (760, 680), (520, 420), 24),
            (760, 680)
        );
    }

    #[test]
    fn a_composer_shrinks_to_fit_a_smaller_app_window_but_keeps_its_minimum() {
        // Minimum 900x600 app window at scale 2 leaves 1704x1104 after margins.
        assert_eq!(
            centered_size((1800, 1200), (1520, 1360), (1040, 840), 48),
            (1520, 1104)
        );
        // An app window smaller than the composer's minimum keeps the minimum.
        assert_eq!(
            centered_size((800, 600), (1520, 1360), (1040, 840), 48),
            (1040, 840)
        );
    }

    #[test]
    fn a_close_request_is_recorded_once_per_window_and_generation() {
        let lifecycle = Lifecycle::default();
        let first = lifecycle.begin_close("composer-a").unwrap();
        assert_eq!(lifecycle.begin_close("composer-a"), Some(first));
        let other = lifecycle.begin_close("composer-b").unwrap();
        assert_ne!(first, other);
        assert!(lifecycle.is_pending("composer-a", first));
        // A late acknowledgement must not close a new window with this label.
        lifecycle.finish("composer-a");
        assert!(!lifecycle.is_pending("composer-a", first));
        let second = lifecycle.begin_close("composer-a").unwrap();
        assert_ne!(first, second);
        assert!(!lifecycle.is_pending("composer-a", first));
        assert!(lifecycle.is_pending("composer-a", second));
    }

    #[test]
    fn cancelling_a_close_allows_the_window_to_be_closed_again() {
        let lifecycle = Lifecycle::default();
        let first = lifecycle.begin_close("composer-a").unwrap();
        assert!(lifecycle.cancel(Some(("composer-a", first))).is_some());
        let second = lifecycle.begin_close("composer-a").unwrap();
        assert_ne!(first, second);
        assert!(lifecycle.cancel(Some(("composer-a", first))).is_none());
        assert!(lifecycle.is_pending("composer-a", second));
    }

    #[test]
    fn cancelled_quit_acknowledgements_cannot_complete_a_later_quit() {
        let lifecycle = Lifecycle::default();
        let first = lifecycle.begin_quit(["composer-a".to_owned()]).unwrap();
        assert!(lifecycle.begin_close("composer-b").is_none());
        assert!(lifecycle.cancel(Some(("composer-a", first))).is_some());
        let second = lifecycle.begin_quit(["composer-a".to_owned()]).unwrap();
        assert!(!lifecycle.is_pending("composer-a", first));
        assert!(!lifecycle.accepts_close("composer-a", Some(first), false));
        assert!(!lifecycle.accepts_close("composer-a", None, false));
        assert!(lifecycle.accepts_close("composer-a", Some(second), false));
        assert!(lifecycle.accepts_close("composer-a", None, true));
        assert!(lifecycle.cancel_generation(first).is_none());
        assert!(!lifecycle.complete_quit(first));
        assert!(!lifecycle.complete_quit(second));
        lifecycle.finish("composer-a");
        assert!(lifecycle.complete_quit(second));
        assert!(lifecycle.cancel(None).is_none());
    }

    #[test]
    fn main_settings_ack_is_required_and_bound_to_the_quit_attempt() {
        let lifecycle = Lifecycle::default();
        let first = lifecycle.begin_quit([MAIN_WINDOW.to_owned()]).unwrap();
        assert!(!lifecycle.complete_quit(first));
        lifecycle.cancel_generation(first).unwrap();
        let second = lifecycle.begin_quit([MAIN_WINDOW.to_owned()]).unwrap();
        assert!(lifecycle.confirm_main(first).is_err());
        assert!(!lifecycle.complete_quit(second));
        lifecycle.confirm_main(second).unwrap();
        assert!(lifecycle.confirm_main(second).is_err());
        assert!(lifecycle.complete_quit(second));
    }

    #[test]
    fn hidden_windows_and_reopen_state_follow_quit_generations() {
        let lifecycle = Lifecycle::default();
        assert_eq!(
            lifecycle.reopen_during_quit(false, &[]).0,
            ReopenOutcome::NotQuitting
        );
        assert!(!lifecycle.saved_main_state_on_quit());
        assert_eq!(lifecycle.take_relaunch_on_exit(), None);

        // Ordinary composer close cancellation does not mark a whole-app quit.
        let close_gen = lifecycle.begin_close("composer-a").unwrap();
        let single_cancel = lifecycle.cancel(Some(("composer-a", close_gen))).unwrap();
        assert!(!single_cancel.was_quit);
        assert!(single_cancel.hidden_windows.is_empty());
        assert!(single_cancel.pending_mailto.is_empty());

        // Cancellable quit records hidden windows and saved-main-state per generation.
        let q1 = lifecycle
            .begin_quit([MAIN_WINDOW.to_owned(), "composer-a".to_owned()])
            .unwrap();
        assert!(!lifecycle.record_hidden_for_quit(
            q1 + 1,
            vec![MAIN_WINDOW.to_owned()],
            true,
            Some(b"stale".to_vec()),
        ));
        assert!(lifecycle.record_hidden_for_quit(
            q1,
            vec![MAIN_WINDOW.to_owned(), "composer-a".to_owned()],
            true,
            Some(b"{\"main\":{}}".to_vec()),
        ));
        assert!(lifecycle.saved_main_state_on_quit());

        // Reopen during cancellable ordinary quit cancels it and returns hidden windows.
        let (outcome, cancelled) = lifecycle.reopen_during_quit(false, &[]);
        assert_eq!(outcome, ReopenOutcome::CancelledQuit);
        let cancelled = cancelled.unwrap();
        assert!(cancelled.was_quit);
        assert_eq!(cancelled.request.generation, q1);
        assert_eq!(
            cancelled.hidden_windows,
            vec![MAIN_WINDOW.to_owned(), "composer-a".to_owned()]
        );
        assert!(cancelled.pending_mailto.is_empty());
        assert!(!lifecycle.saved_main_state_on_quit());
        assert_eq!(lifecycle.take_saved_main_state_snapshot(), None);
        assert_eq!(lifecycle.take_relaunch_on_exit(), None);
        // Late hide for the already-cancelled generation is ignored.
        assert!(!lifecycle.record_hidden_for_quit(
            q1,
            vec![MAIN_WINDOW.to_owned()],
            true,
            Some(b"late".to_vec()),
        ));

        // A composer entering CLOSE_SETTLE teardown (`mark_closing`) is excluded
        // from restore_windows_after_cancel until `finish` runs on Destroyed.
        let q_close = lifecycle
            .begin_quit([
                MAIN_WINDOW.to_owned(),
                "composer-a".to_owned(),
                "composer-b".to_owned(),
            ])
            .unwrap();
        assert!(lifecycle.record_hidden_for_quit(
            q_close,
            vec![
                MAIN_WINDOW.to_owned(),
                "composer-a".to_owned(),
                "composer-b".to_owned(),
            ],
            true,
            Some(b"{\"main\":{\"x\":10}}".to_vec()),
        ));
        lifecycle.mark_closing("composer-a");
        assert!(lifecycle.is_closing("composer-a"));
        assert!(!lifecycle.is_closing("composer-b"));
        let cancelled_close = lifecycle.cancel(Some(("composer-b", q_close))).unwrap();
        assert_eq!(
            cancelled_close.hidden_windows,
            vec![MAIN_WINDOW.to_owned(), "composer-b".to_owned()]
        );
        assert!(lifecycle.is_closing("composer-a"));
        lifecycle.finish("composer-a");
        assert!(!lifecycle.is_closing("composer-a"));

        // Reopen during an armed updater/storage restart does NOT cancel quit;
        // if that quit later fails to save and cancels, relaunch_on_exit is cleared
        // and any buffered mailto requests are transferred once for immediate replay.
        let q2 = lifecycle.begin_quit([MAIN_WINDOW.to_owned()]).unwrap();
        let urls = [
            "mailto:a@example.com".to_owned(),
            "mailto:b@example.com".to_owned(),
        ];
        let (outcome, cancelled) = lifecycle.reopen_during_quit(true, &urls);
        assert_eq!(outcome, ReopenOutcome::RelaunchArmed);
        assert!(cancelled.is_none());
        assert_eq!(lifecycle.current_quit(), Some(q2));
        let failed = lifecycle.cancel_generation(q2).unwrap();
        assert!(failed.was_quit);
        assert_eq!(failed.pending_mailto, urls);
        assert_eq!(lifecycle.take_relaunch_on_exit(), None);
        // Repeated cancellation cannot yield the already-transferred mailto URLs again.
        assert!(lifecycle.cancel_generation(q2).is_none());
        let q2_retry = lifecycle.begin_quit([MAIN_WINDOW.to_owned()]).unwrap();
        let retry_cancelled = lifecycle.cancel_generation(q2_retry).unwrap();
        assert!(retry_cancelled.pending_mailto.is_empty());

        // Once quit completes irreversibly (`exiting = true`), reopen arms
        // relaunch_on_exit with bounded mailto forwarding and consumes once.
        let q3 = lifecycle.begin_quit([MAIN_WINDOW.to_owned()]).unwrap();
        assert!(lifecycle.record_hidden_for_quit(
            q3,
            vec![MAIN_WINDOW.to_owned()],
            true,
            Some(b"{\"main\":{\"width\":1200}}".to_vec()),
        ));
        lifecycle.confirm_main(q3).unwrap();
        assert!(lifecycle.complete_quit(q3));
        assert!(lifecycle.saved_main_state_on_quit());
        assert_eq!(
            lifecycle.take_saved_main_state_snapshot(),
            Some(b"{\"main\":{\"width\":1200}}".to_vec())
        );
        assert_eq!(lifecycle.take_saved_main_state_snapshot(), None);
        let batch: Vec<String> = (0..12)
            .map(|i| format!("mailto:u{i}@example.com"))
            .collect();
        let (outcome, cancelled) = lifecycle.reopen_during_quit(false, &batch);
        assert_eq!(outcome, ReopenOutcome::RelaunchArmed);
        assert!(cancelled.is_none());
        let mailtos = lifecycle.take_relaunch_on_exit().unwrap();
        assert_eq!(mailtos.len(), crate::mailto::MAX_MAILTO_URLS);
        assert_eq!(mailtos[0], "mailto:u0@example.com");
        assert_eq!(mailtos[7], "mailto:u7@example.com");
        assert_eq!(lifecycle.take_relaunch_on_exit(), None);
    }

    #[test]
    fn cancelling_armed_restart_transfers_pending_mailto_once_for_both_cancel_paths() {
        // Composer-initiated cancellation (`Lifecycle::cancel`) replays once.
        let lifecycle = Lifecycle::default();
        let queue = crate::mailto::MailtoQueue::default();
        let gen1 = lifecycle.begin_quit(["composer-a".to_owned()]).unwrap();
        let queued1 = ["mailto:composer-cancel@example.com".to_owned()];
        assert_eq!(
            lifecycle.reopen_during_quit(true, &queued1).0,
            ReopenOutcome::RelaunchArmed
        );
        let cancelled = lifecycle.cancel(Some(("composer-a", gen1))).unwrap();
        assert!(cancelled.was_quit);
        assert_eq!(cancelled.pending_mailto, queued1);
        assert!(
            queue
                .enqueue_or_take_ready(cancelled.pending_mailto)
                .is_none()
        );
        assert_eq!(queue.pending_for_test(), queued1);
        assert_eq!(lifecycle.take_relaunch_on_exit(), None);
        assert!(lifecycle.cancel(Some(("composer-a", gen1))).is_none());
        assert!(lifecycle.cancel(None).is_none());

        // Timeout / main-window cancellation (`Lifecycle::cancel_generation`) replays once.
        let gen2 = lifecycle.begin_quit([MAIN_WINDOW.to_owned()]).unwrap();
        let queued2 = ["mailto:timeout-cancel@example.com".to_owned()];
        assert_eq!(
            lifecycle.reopen_during_quit(true, &queued2).0,
            ReopenOutcome::RelaunchArmed
        );
        let cancelled = lifecycle.cancel_generation(gen2).unwrap();
        assert!(cancelled.was_quit);
        assert_eq!(cancelled.pending_mailto, queued2);
        assert!(
            queue
                .enqueue_or_take_ready(cancelled.pending_mailto)
                .is_none()
        );
        assert_eq!(
            queue.pending_for_test(),
            [queued1[0].clone(), queued2[0].clone()]
        );
        assert_eq!(lifecycle.take_relaunch_on_exit(), None);
        assert!(lifecycle.cancel_generation(gen2).is_none());
    }

    #[test]
    fn command_arguments_are_strict() {
        use mailx_core::{QueueSendRequest, UnknownResolution};
        use mailx_host_rpc::{
            IdArgs,
            drafts::DraftListArgs,
            outbox::{OutboxListArgs, ResolveArgs},
        };
        let id = uuid::Uuid::new_v4().to_string();
        let json = |value| InvokeBody::Json(value);
        assert!(parse::<OpenArgs>(&json(json!({"draftId": id}))).is_ok());
        assert!(parse::<OpenArgs>(&json(json!({"draftId": id, "fresh": true}))).is_ok());
        assert!(parse::<OpenArgs>(&json(json!({"draftId": id, "x": 1}))).is_err());
        assert!(parse::<IdArgs>(&json(json!({"id": id}))).is_ok());
        assert!(parse::<IdArgs>(&json(json!({}))).is_err());
        assert!(parse::<CloseArgs>(&json(json!({"force": true}))).is_ok());
        assert!(parse::<CloseArgs>(&json(json!({}))).is_err());
        let list = parse::<OutboxListArgs>(&json(json!({}))).unwrap();
        assert_eq!((list.account_id, list.include_all), (None, false));
        assert!(parse::<DraftListArgs>(&json(json!({"accountId": null}))).is_ok());
        let resolve = parse::<ResolveArgs>(&json(
            json!({"id": id, "choice": "markSent", "clientMutationId": id}),
        ))
        .unwrap();
        assert_eq!(resolve.choice, UnknownResolution::MarkSent);
        // The principal is never part of a request.
        let queue = parse::<QueueSendRequest>(&json(
            json!({"draftId": id, "expectedRevision": 1, "clientMutationId": id}),
        ));
        assert!(queue.is_ok());
        assert!(
            parse::<QueueSendRequest>(&json(json!({
                "draftId": id, "expectedRevision": 1, "clientMutationId": id, "caller": "composer"
            })))
            .is_err()
        );
    }

    #[test]
    fn only_a_visible_unminimized_main_window_anchors_a_composer() {
        assert!(should_center_on_main(true, false));
        assert!(!should_center_on_main(true, true));
        assert!(!should_center_on_main(false, false));
        assert!(!should_center_on_main(false, true));
    }

    #[test]
    fn saved_composer_size_sanitizes_bounds_and_preserves_fractional_dpi_precision() {
        assert_eq!(SavedComposerSize::sanitize(0.0, 680.0), None);
        assert_eq!(SavedComposerSize::sanitize(760.0, -10.0), None);
        assert_eq!(SavedComposerSize::sanitize(f64::NAN, 680.0), None);
        assert_eq!(SavedComposerSize::sanitize(f64::INFINITY, 680.0), None);
        // Below minimum is clamped up to MIN_WIDTH x MIN_HEIGHT.
        assert_eq!(
            SavedComposerSize::sanitize(300.0, 200.0),
            Some(SavedComposerSize {
                width: MIN_WIDTH,
                height: MIN_HEIGHT,
            })
        );
        // Above upper sanity bound is clamped down.
        assert_eq!(
            SavedComposerSize::sanitize(99_999.0, 99_999.0),
            Some(SavedComposerSize {
                width: MAX_REMEMBERED_LOGICAL_EXTENT,
                height: MAX_REMEMBERED_LOGICAL_EXTENT,
            })
        );
        // Fractional DPI (125% and 150%) round-trips to the exact physical pixel.
        for scale in [1.25_f64, 1.5_f64] {
            let physical = (1425_u32, 1001_u32);
            let saved = SavedComposerSize::sanitize(
                f64::from(physical.0) / scale,
                f64::from(physical.1) / scale,
            )
            .unwrap();
            assert_eq!((saved.width * scale).round() as u32, physical.0);
            assert_eq!((saved.height * scale).round() as u32, physical.1);
        }
    }

    #[test]
    fn composer_resize_tracker_ignores_initial_dpi_moves_and_special_states() {
        let mut tracker = ComposerResizeTracker::new((760.0, 680.0));
        // Initial OS creation / show resize at scale 1.5 -> ignored.
        assert_eq!(tracker.record((1140, 1020), 1.5, false, false, false), None);
        // Dragging window across monitors (scale 1.5 -> 1.0) without resizing -> ignored.
        assert_eq!(tracker.record((760, 680), 1.0, false, false, false), None);
        // Minor 1-2px rounding jitter before user resizes -> ignored.
        assert_eq!(tracker.record((762, 678), 1.0, false, false, false), None);
        // Minimized, maximized, and fullscreen resizes are ignored (Scheme A).
        assert_eq!(tracker.record((0, 0), 1.0, true, false, false), None);
        assert_eq!(tracker.record((2560, 1392), 1.0, false, true, false), None);
        assert_eq!(tracker.record((2560, 1440), 1.0, false, false, true), None);
        // Actual user resize trips the latch and records logical size.
        let resized = tracker.record((1500, 1260), 1.5, false, false, false);
        assert_eq!(
            resized,
            Some(SavedComposerSize {
                width: 1000.0,
                height: 840.0,
            })
        );
        // Subsequent maximize is still ignored.
        assert_eq!(tracker.record((2560, 1392), 1.0, false, true, false), None);
        // Once the latch is tripped, resizing back to the initial 760x680 IS recorded.
        assert_eq!(
            tracker.record((760, 680), 1.0, false, false, false),
            Some(SavedComposerSize {
                width: 760.0,
                height: 680.0,
            })
        );
    }

    #[test]
    fn composer_physical_size_respects_remembered_size_even_when_larger_than_main() {
        // Without a remembered size, default 760x680 shrinks inside a small 900x600 main window.
        assert_eq!(
            composer_physical_size(Some((900, 600)), Some((1920, 1040)), 1.0, None),
            (760, 552)
        );
        // With a remembered size larger than main (1180x800), it is NOT shrunk by main.
        let remembered = SavedComposerSize {
            width: 1050.0,
            height: 860.0,
        };
        assert_eq!(
            composer_physical_size(Some((1180, 800)), Some((2560, 1392)), 1.0, Some(remembered)),
            (1050, 860)
        );
        // Remembered size larger than a smaller laptop work_area IS clamped to work_area.
        assert_eq!(
            composer_physical_size(Some((1180, 800)), Some((1280, 720)), 1.0, Some(remembered)),
            (1050, 720)
        );
        // Hidden / background main window (app_size = None) still uses remembered size.
        assert_eq!(
            composer_physical_size(None, Some((1920, 1040)), 1.0, Some(remembered)),
            (1050, 860)
        );
    }

    #[test]
    fn a_remembered_composer_larger_than_main_centers_and_stays_in_work_area() {
        // Main window is 1180x800 at (300, 120); composer is 1300x900 on 2560x1392 work area.
        let anchor = ((300, 120), (1180, 800));
        let size = (1300, 900);
        let work_area = Some(((0, 0), (2560, 1392)));
        // Middle of anchor is (890, 520), so top-left is (890 - 650, 520 - 450) = (240, 70).
        assert_eq!(centered_position(anchor, 32, 0, size, work_area), (240, 70));
        assert_eq!(
            centered_position(anchor, 32, 1, size, work_area),
            (272, 102)
        );
        // Near top edge of work area: clamped so title bar never goes above work_area.top.
        assert_eq!(
            centered_position(((300, 20), (1180, 800)), 32, 0, size, work_area),
            (240, 0)
        );
    }

    #[test]
    fn saved_composer_size_persists_atomically_and_recovers_from_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(COMPOSER_WINDOW_STATE_FILE);
        assert_eq!(read_saved_composer_size(&file), None);

        let saved = SavedComposerSize {
            width: 980.5,
            height: 790.25,
        };
        write_saved_composer_size(&file, saved).unwrap();
        assert_eq!(read_saved_composer_size(&file), Some(saved));

        // Corrupt JSON recovers cleanly as None.
        std::fs::write(&file, b"{not valid json").unwrap();
        assert_eq!(read_saved_composer_size(&file), None);

        // Out-of-range values on disk are sanitized on read.
        std::fs::write(&file, br#"{"width": 100, "height": 50000}"#).unwrap();
        assert_eq!(
            read_saved_composer_size(&file),
            Some(SavedComposerSize {
                width: MIN_WIDTH,
                height: MAX_REMEMBERED_LOGICAL_EXTENT,
            })
        );

        // Repeated replacements overwrite cleanly and leave no leftover .tmp/.bak files.
        let state = ComposerWindowState::default();
        let first = SavedComposerSize {
            width: 900.0,
            height: 700.0,
        };
        let second = SavedComposerSize {
            width: 1120.0,
            height: 840.0,
        };
        state.record(first);
        state.flush_to_path(&file);
        assert_eq!(read_saved_composer_size(&file), Some(first));
        state.record(second);
        state.flush_to_path(&file);
        assert_eq!(read_saved_composer_size(&file), Some(second));
        assert_eq!(state.take_dirty(), None);
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0], COMPOSER_WINDOW_STATE_FILE);
    }
}
