//! The unread number on the app icon: the Dock on macOS, the launcher on
//! Linux (through the Unity launcher API, where the desktop supports it).
//! Windows has no badge count: there the number is drawn into a taskbar
//! overlay icon on the main window, and the tray icon gets a dot.
//!
//! The number is the core's (`MailxCore::badge_count`), recomputed in the
//! background after events that can change unread counts, so it stays right
//! while the main window is hidden. Bursts are coalesced and unchanged
//! numbers are skipped after a successful update.
//!
//! A surface can also lose a number it was rightly given: Windows ties the
//! taskbar overlay to the button, which a recreated window replaces, and the
//! tray icon can come and go with the notification area. So the last number is
//! put back on a slow timer and whenever the main window comes to the front,
//! without reading the count again.

/// Ignore progress-only sync events. Always reconcile at the end of a round,
/// including partial failures, and never delay local actions or new mail.
#[derive(Default)]
pub(crate) struct SyncUpdates {
    accounts: std::sync::Mutex<std::collections::HashMap<String, Revision>>,
}

struct Revision {
    generation: u32,
    sequence: u32,
    listing: u32,
    folders: Vec<(String, u32)>,
}

impl Revision {
    fn from_sync(sync: &mailx_core::AccountSyncState) -> Self {
        Self {
            generation: sync.generation,
            sequence: sync.sequence,
            listing: sync.folder_revision,
            folders: sync
                .folders
                .iter()
                .map(|f| (f.folder_id.clone(), f.data_revision))
                .collect(),
        }
    }

    fn matches(&self, sync: &mailx_core::AccountSyncState) -> bool {
        self.generation == sync.generation
            && self.listing == sync.folder_revision
            && self.folders.len() == sync.folders.len()
            && self
                .folders
                .iter()
                .zip(&sync.folders)
                .all(|((id, rev), f)| id == &f.folder_id && *rev == f.data_revision)
    }
}

impl SyncUpdates {
    pub(crate) fn needs_refresh(&self, sync: &mailx_core::AccountSyncState) -> bool {
        let Ok(mut accounts) = self.accounts.lock() else {
            return true;
        };
        if let Some(previous) = accounts.get_mut(&sync.account_id) {
            // Reject stale out-of-order deliveries within the same worker generation.
            if sync.generation == previous.generation && sync.sequence < previous.sequence {
                return false;
            }
            if previous.matches(sync) {
                previous.sequence = sync.sequence;
                return sync.phase != mailx_core::SyncPhase::Syncing;
            }
            *previous = Revision::from_sync(sync);
            return true;
        }
        accounts.insert(sync.account_id.clone(), Revision::from_sync(sync));
        true
    }

    pub(crate) fn retire(&self, account: &str) {
        if let Ok(mut accounts) = self.accounts.lock() {
            accounts.remove(account);
        }
    }
}

/// Whether this platform can show a number on the app icon.
pub(crate) const SUPPORTED: bool = cfg!(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "windows"
));

/// Starts the background updater; also run once the core is ready.
pub(crate) fn setup(app: &tauri::AppHandle) {
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    imp::setup(app);
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let _ = app;
}

/// Asks for the number to be recomputed soon. Cheap; call it after anything
/// that may change unread counts or the badge settings.
pub(crate) fn refresh(app: &tauri::AppHandle) {
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    imp::refresh(app);
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let _ = app;
}

/// Lays the last number over the main window's taskbar button and on the tray
/// icon again, without reading the count. Windows ties the overlay to the
/// button, which goes away while the window is hidden or released, so this
/// runs whenever the main window comes to the front.
pub(crate) fn reapply(app: &tauri::AppHandle) {
    #[cfg(target_os = "windows")]
    imp::repaint_soon(app);
    #[cfg(not(target_os = "windows"))]
    let _ = app;
}

/// What one attempt to paint a surface did. Windows only: the other platforms
/// keep their number on an icon the system does not take away.
#[cfg(any(test, target_os = "windows"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Painted {
    /// The surface took the number.
    Shown,
    /// The surface is not there right now (no window, no tray icon). Nothing
    /// failed: the repaint pass puts the number back once it returns.
    Absent,
    /// The surface was there and refused the number.
    Failed,
}

/// Whether this attempt starts a new break, which is what gets recorded: a
/// surface that keeps failing is one problem, not one per attempt. An
/// absent surface is neither a failure nor a recovery, so it leaves the
/// break latch alone.
#[cfg(any(test, target_os = "windows"))]
fn first_break(failed: &std::sync::atomic::AtomicBool, painted: Painted) -> bool {
    match painted {
        Painted::Failed => !failed.swap(true, std::sync::atomic::Ordering::SeqCst),
        Painted::Shown => {
            failed.store(false, std::sync::atomic::Ordering::SeqCst);
            false
        }
        Painted::Absent => false,
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
mod imp {
    use std::sync::Arc;
    use std::time::Duration;

    #[cfg(target_os = "windows")]
    use mailx_core::diagnostics::{DiagnosticEvent, UnreadSurface};
    #[cfg(target_os = "windows")]
    use std::sync::atomic::Ordering;
    use tauri::{AppHandle, Manager};
    use tokio::sync::Notify;

    #[cfg(target_os = "windows")]
    use super::Painted;
    use crate::state::DesktopState;
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    use crate::window_chrome::MAIN_WINDOW;

    /// How long a burst of changes (a sync round, a batch of marks) settles
    /// before the number is read.
    const SETTLE: Duration = Duration::from_millis(300);

    struct BadgeState {
        wake: Arc<Notify>,
    }

    pub(super) fn setup(app: &AppHandle) {
        let wake = Arc::new(Notify::new());
        app.manage(BadgeState { wake: wake.clone() });
        #[cfg(target_os = "windows")]
        app.manage(Overlay::default());
        let compute_app = app.clone();
        let apply_app = app.clone();
        tauri::async_runtime::spawn(super::run(
            wake,
            SETTLE,
            move || {
                let app = compute_app.clone();
                async move {
                    tauri::async_runtime::spawn_blocking(move || current_count(&app))
                        .await
                        .ok()
                        .flatten()
                }
            },
            move |count| {
                let app = apply_app.clone();
                async move { apply_badge(&app, count).await }
            },
        ));
        let ready_app = app.clone();
        app.state::<DesktopState>()
            .add_ready_hook(move || refresh(&ready_app));
        // A surface can lose a number it was rightly given: a recreated taskbar
        // button, a tray icon the notification area took away and gave back.
        // Nothing tells us that happened, so the number is put back on a slow
        // timer. A repaint costs one icon draw and one shell call.
        #[cfg(target_os = "windows")]
        {
            let timer_app = app.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(RECONCILE).await;
                    repaint(&timer_app).await;
                }
            });
        }
        refresh(app);
    }

    /// Updates the macOS Dock tile directly without requiring a live main
    /// window, so unread counts stay accurate while the UI is released.
    #[cfg(target_os = "macos")]
    async fn apply_badge(app: &AppHandle, count: Option<i64>) -> bool {
        use objc2_app_kit::NSApplication;
        use objc2_foundation::{MainThreadMarker, NSString};

        let (tx, rx) = tokio::sync::oneshot::channel();
        let handle = app.clone();
        let label = count.map(|value| value.to_string());
        if app
            .run_on_main_thread(move || {
                let applied = MainThreadMarker::new().is_some_and(|mtm| {
                    crate::tray::unread(&handle, count);
                    let tile = NSApplication::sharedApplication(mtm).dockTile();
                    let value = label.as_deref().map(NSString::from_str);
                    tile.setBadgeLabel(value.as_deref());
                    true
                });
                let _ = tx.send(applied);
            })
            .is_err()
        {
            return false;
        }
        rx.await.unwrap_or(false)
    }

    #[cfg(target_os = "linux")]
    async fn apply_badge(app: &AppHandle, count: Option<i64>) -> bool {
        app.get_webview_window(MAIN_WINDOW)
            .is_some_and(|window| window.set_badge_count(count).is_ok())
    }

    /// The number Windows should show, kept for when the main window (and
    /// with it the taskbar button) comes back, and for the repaint pass.
    #[cfg(target_os = "windows")]
    #[derive(Default)]
    struct Overlay {
        count: std::sync::atomic::AtomicU32,
        /// Whether the last paint of each surface failed, so one break is
        /// recorded once rather than on every attempt.
        tray_failed: std::sync::atomic::AtomicBool,
        overlay_failed: std::sync::atomic::AtomicBool,
    }

    /// How often both surfaces are repainted from the stored number. A repaint
    /// never reads the count, so the storage layer is left alone.
    #[cfg(target_os = "windows")]
    const RECONCILE: std::time::Duration = std::time::Duration::from_secs(60);

    /// Stores the number, then updates the tray dot and, when the main window
    /// exists, the taskbar overlay. Each surface reports for itself, so one
    /// being absent does not make the other look unapplied.
    #[cfg(target_os = "windows")]
    async fn apply_badge(app: &AppHandle, count: Option<i64>) -> bool {
        let count = count.map_or(0, |value| u32::try_from(value).unwrap_or(u32::MAX));
        let overlay = app.state::<Overlay>();
        overlay.count.store(count, Ordering::SeqCst);
        let tray = crate::tray::set_unread(app, count).await;
        let taskbar = paint_overlay(app);
        note(app, &overlay, UnreadSurface::Tray, tray);
        note(app, &overlay, UnreadSurface::TaskbarOverlay, taskbar);
        // Absent surfaces are not retried here: the repaint pass puts the
        // number back as soon as the window or the icon returns, and reading
        // the count again for that would cost a database pass.
        tray != Painted::Failed && taskbar != Painted::Failed
    }

    /// Puts the stored number on both surfaces again, without reading it and
    /// without ending a new-mail flash.
    #[cfg(target_os = "windows")]
    async fn repaint(app: &AppHandle) {
        let Some(overlay) = app.try_state::<Overlay>() else {
            return;
        };
        let tray = crate::tray::repaint(app).await;
        let taskbar = paint_overlay(app);
        note(app, &overlay, UnreadSurface::Tray, tray);
        note(app, &overlay, UnreadSurface::TaskbarOverlay, taskbar);
    }

    #[cfg(target_os = "windows")]
    pub(super) fn repaint_soon(app: &AppHandle) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { repaint(&app).await });
    }

    /// Lays the stored number over the main window's taskbar button.
    #[cfg(target_os = "windows")]
    fn paint_overlay(app: &AppHandle) -> Painted {
        let Some(overlay) = app.try_state::<Overlay>() else {
            return Painted::Failed;
        };
        let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
            return Painted::Absent;
        };
        let count = overlay.count.load(Ordering::SeqCst);
        let image = crate::unread_icons::overlay(count).map(|pixels| {
            tauri::image::Image::new_owned(
                pixels,
                crate::unread_icons::SIZE,
                crate::unread_icons::SIZE,
            )
        });
        if window.set_overlay_icon(image).is_ok() {
            Painted::Shown
        } else {
            Painted::Failed
        }
    }

    /// Records a surface that refused the number, once per break.
    #[cfg(target_os = "windows")]
    fn note(app: &AppHandle, overlay: &Overlay, surface: UnreadSurface, painted: Painted) {
        let failed = match surface {
            UnreadSurface::Tray => &overlay.tray_failed,
            UnreadSurface::TaskbarOverlay => &overlay.overlay_failed,
        };
        if super::first_break(failed, painted) {
            crate::diagnostics::record(app, DiagnosticEvent::UnreadIndicatorFailed { surface });
        }
    }

    pub(super) fn refresh(app: &AppHandle) {
        if let Some(state) = app.try_state::<BadgeState>() {
            state.wake.notify_one();
        }
    }

    /// `None` while the core is not open or settings cannot be read: the
    /// icon then keeps what it shows.
    fn current_count(app: &AppHandle) -> Option<u32> {
        let state = app.try_state::<DesktopState>()?;
        let settings = state.badge_settings()?;
        if !settings.enabled {
            return Some(0);
        }
        state.core().ok()?.badge_count(&settings).ok()
    }
}

/// What the icon shows, so an unchanged number costs no system call.
#[cfg(any(test, target_os = "macos", target_os = "linux", target_os = "windows"))]
#[derive(Default)]
struct Shown(Option<u32>);

#[cfg(any(test, target_os = "macos", target_os = "linux", target_os = "windows"))]
impl Shown {
    /// The badge to set for `count` (`None` clears it), or nothing when the
    /// icon already shows that number.
    fn change(&self, count: u32) -> Option<Option<i64>> {
        (self.0 != Some(count)).then(|| (count > 0).then(|| i64::from(count)))
    }
}

/// Waits for a wake-up, lets the burst settle for `settle`, reads the number
/// and applies it if it changed. A wake-up during the work is kept and runs
/// the loop once more, so no change is missed.
#[cfg(any(test, target_os = "macos", target_os = "linux", target_os = "windows"))]
async fn run<C, F, A, AF>(
    wake: std::sync::Arc<tokio::sync::Notify>,
    settle: std::time::Duration,
    mut compute: C,
    mut apply: A,
) where
    C: FnMut() -> F,
    F: std::future::Future<Output = Option<u32>>,
    A: FnMut(Option<i64>) -> AF,
    AF: std::future::Future<Output = bool>,
{
    let mut shown = Shown::default();
    loop {
        wake.notified().await;
        tokio::time::sleep(settle).await;
        let Some(count) = compute().await else {
            continue;
        };
        if let Some(badge) = shown.change(count) {
            // Windows can update the tray before the taskbar overlay fails.
            // The previous count is then unsafe to skip on the next refresh.
            shown = Shown(apply(badge).await.then_some(count));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tokio::sync::Notify;

    use super::*;

    #[test]
    fn sync_progress_skips_reads_but_changes_and_round_end_refresh() {
        use mailx_core::{AccountSyncState, FolderSyncPhase, FolderSyncState, SyncPhase};

        let updates = SyncUpdates::default();
        let mut sync = AccountSyncState {
            account_id: "a".into(),
            mailbox_source_id: None,
            generation: 1,
            sequence: 1,
            folder_revision: 1,
            folders: vec![FolderSyncState {
                folder_id: "inbox".into(),
                phase: FolderSyncPhase::Waiting,
                last_synced_at: None,
                failure: None,
                failure_since: None,
                data_revision: 0,
            }],
            phase: SyncPhase::Syncing,
            last_synced_at: None,
            failure: None,
            failure_since: None,
        };
        assert!(updates.needs_refresh(&sync));
        sync.sequence += 1;
        sync.folders[0].phase = FolderSyncPhase::Syncing;
        assert!(!updates.needs_refresh(&sync));
        // Out-of-order older snapshots in the same generation are ignored.
        let mut stale = sync.clone();
        stale.sequence = 1;
        stale.folders[0].data_revision = 99;
        assert!(!updates.needs_refresh(&stale));
        sync.folders[0].data_revision += 1;
        assert!(updates.needs_refresh(&sync));
        // A different folder id with the same data_revision still refreshes.
        sync.sequence += 1;
        sync.folders[0].folder_id = "inbox-v2".into();
        assert!(updates.needs_refresh(&sync));
        sync.folder_revision += 1;
        assert!(updates.needs_refresh(&sync));
        // New generation resets sequence to 1 and must still refresh.
        sync.generation += 1;
        sync.sequence = 1;
        assert!(updates.needs_refresh(&sync));
        updates.retire("a");
        assert!(updates.needs_refresh(&sync));
        sync.phase = SyncPhase::Idle;
        assert!(updates.needs_refresh(&sync));
        sync.phase = SyncPhase::Failed;
        assert!(updates.needs_refresh(&sync));
    }

    #[test]
    fn one_break_is_recorded_once_and_a_recovery_rearms_it() {
        let failed = std::sync::atomic::AtomicBool::new(false);
        assert!(first_break(&failed, Painted::Failed));
        assert!(!first_break(&failed, Painted::Failed));
        assert!(!first_break(&failed, Painted::Absent));
        assert!(!first_break(&failed, Painted::Failed));
        assert!(!first_break(&failed, Painted::Shown));
        assert!(first_break(&failed, Painted::Failed));
    }

    #[test]
    fn zero_clears_and_only_changes_reach_the_system() {
        let mut shown = Shown::default();
        // The first number always goes out, so a stale badge is cleared too.
        assert_eq!(shown.change(0), Some(None));
        shown = Shown(Some(0));
        assert_eq!(shown.change(0), None);
        assert_eq!(shown.change(12), Some(Some(12)));
        shown = Shown(Some(12));
        assert_eq!(shown.change(12), None);
        assert_eq!(shown.change(0), Some(None));
        assert_eq!(shown.change(u32::MAX), Some(Some(i64::from(u32::MAX))));
    }

    #[tokio::test]
    async fn a_burst_is_read_once_and_an_unchanged_number_is_not_applied_again() {
        let wake = Arc::new(Notify::new());
        let reads = Arc::new(Mutex::new(0u32));
        let number = Arc::new(Mutex::new(Some(3u32)));
        let applied = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn(run(
            wake.clone(),
            Duration::from_millis(40),
            {
                let reads = reads.clone();
                let number = number.clone();
                move || {
                    *reads.lock().unwrap() += 1;
                    let value = *number.lock().unwrap();
                    async move { value }
                }
            },
            {
                let applied = applied.clone();
                move |badge| {
                    applied.lock().unwrap().push(badge);
                    async { true }
                }
            },
        ));
        let settle = || tokio::time::sleep(Duration::from_millis(200));

        for _ in 0..5 {
            wake.notify_one();
        }
        settle().await;
        assert_eq!(*reads.lock().unwrap(), 1);
        assert_eq!(*applied.lock().unwrap(), [Some(3)]);

        // Same number: read again, nothing sent to the system.
        wake.notify_one();
        settle().await;
        assert_eq!(*reads.lock().unwrap(), 2);
        assert_eq!(applied.lock().unwrap().len(), 1);

        // Core not ready: nothing changes, and the next number still goes out.
        *number.lock().unwrap() = None;
        wake.notify_one();
        settle().await;
        *number.lock().unwrap() = Some(0);
        wake.notify_one();
        settle().await;
        assert_eq!(*applied.lock().unwrap(), [Some(3), None]);
        task.abort();
    }

    #[tokio::test]
    async fn clears_a_partial_update_even_when_the_count_returns_to_zero() {
        let wake = Arc::new(Notify::new());
        let done = Notify::new();
        // (unread count, main window available). The tray changes even without a window.
        let mut steps = [(0, true), (1, false), (0, false), (0, true), (0, true)].into_iter();
        let window = std::cell::Cell::new(true);
        let mut applied = Vec::new();
        let updater = run(
            wake.clone(),
            Duration::ZERO,
            || {
                // Queue the next refresh, finishing only after the last apply.
                let count = steps.next().map(|(count, available)| {
                    window.set(available);
                    wake.notify_one();
                    count
                });
                if count.is_none() {
                    done.notify_one();
                }
                std::future::ready(count)
            },
            |badge| {
                applied.push(badge);
                std::future::ready(window.get())
            },
        );
        wake.notify_one();
        tokio::select! {
            _ = updater => unreachable!(),
            _ = done.notified() => {}
        }
        // Clear in the background, retry on restore, then skip the unchanged zero.
        assert_eq!(applied, [None, Some(1), None, None]);
    }

    #[tokio::test]
    async fn a_failed_update_is_tried_again_next_time() {
        let wake = Arc::new(Notify::new());
        let attempts = Arc::new(Mutex::new(0u32));
        let task = tokio::spawn(run(
            wake.clone(),
            Duration::from_millis(10),
            || async { Some(5) },
            {
                let attempts = attempts.clone();
                move |_| {
                    let mut attempts = attempts.lock().unwrap();
                    *attempts += 1;
                    let ok = *attempts > 1;
                    async move { ok }
                }
            },
        ));
        for _ in 0..3 {
            wake.notify_one();
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        // Failed, succeeded, then unchanged.
        assert_eq!(*attempts.lock().unwrap(), 2);
        task.abort();
    }
}
