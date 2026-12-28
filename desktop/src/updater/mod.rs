//! Desktop update preparation, notification and graceful quit-time installation.
//! The host owns scheduling even when the main window is hidden. Only complete,
//! signature-verified packages are persisted; a fresh manifest gates cache reuse.

use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use mailx_core::{AppError, ErrorCode, OutboxState, SettingsSnapshot, UpdateSource};
use serde::Deserialize;
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, EventTarget, Manager, State, WebviewWindow};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::commands::{EmptyArgs, authorize, parse, respond};
use crate::state::DesktopState;
use crate::window_chrome::MAIN_WINDOW;

mod cache;
mod policy;

use cache::{Cache, InstallRecovery};
#[cfg(test)]
use policy::next_wait;
use policy::{
    AutomaticDownload, CHECK_ATTEMPT_TIMEOUT, CheckSchedule, DOWNLOAD_STALL_TIMEOUT,
    DOWNLOAD_TIMEOUT, FailureStage, InstalledUpdate, ReleaseDetails, Snapshot, UpdateState,
    cap_notes, check_endpoints, download_candidates, is_newer, progress_due,
    same_release_asset_url,
};

pub(crate) const STATE_EVENT: &str = "mailx://updater-state";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    NothingReady,
    Sending,
}

#[derive(Default)]
struct Inner {
    state: Option<UpdateState>,
    update: Option<Update>,
    package: Option<Arc<Vec<u8>>>,
    cache: Option<Cache>,
    download: Option<JoinHandle<()>>,
    check_cancel: Option<tokio::sync::oneshot::Sender<()>>,
    generation: u64,
    checking: bool,
    pending_manual: bool,
    download_manual: bool,
    install_on_quit: bool,
    restart_after_install: bool,
    scheduler_started: bool,
    settings_revision: Option<u64>,
    source: UpdateSource,
    recheck_requested: bool,
    install_failure: Option<String>,
    installed_update_version: Option<String>,
    installed_update: Option<InstalledUpdate>,
    schedule: Option<CheckSchedule>,
    automatic: AutomaticDownload,
}

impl Inner {
    fn state(&self) -> UpdateState {
        self.state.clone().unwrap_or(UpdateState::Idle)
    }

    fn apply_settings(
        &mut self,
        revision: u64,
        enabled: bool,
        source: UpdateSource,
        now: Instant,
    ) -> bool {
        if self
            .settings_revision
            .is_some_and(|current| current >= revision)
        {
            return false;
        }
        let had_settings = self.settings_revision.is_some();
        let source_changed = had_settings && self.source != source;
        self.settings_revision = Some(revision);
        self.source = source;
        let enabling = enabled && !self.automatic.enabled;
        self.automatic.set_enabled(enabled);
        if enabling && !self.state().may_cancel() && !self.state().may_restart() {
            self.download_manual = false;
        }
        if !enabled && !self.download_manual {
            self.cancel_download(false);
            self.install_on_quit = false;
        } else if enabled
            && self.state().may_restart()
            && self
                .update
                .as_ref()
                .is_some_and(|update| !self.automatic.is_paused(&update.version))
        {
            self.install_on_quit = true;
        }
        if source_changed && !self.state().may_restart() {
            let was_checking = self.checking || matches!(self.state(), UpdateState::Checking);
            if self.state().may_cancel() {
                self.cancel_download(false);
            }
            if let Some(cancel) = self.check_cancel.take() {
                let _ = cancel.send(());
            }
            self.generation += 1;
            self.checking = false;
            self.automatic.reset_attempts();
            if let Some(failed_version) = self.install_failure.clone() {
                let details = self.update.as_ref().map(release_details);
                self.state = Some(UpdateState::Failed {
                    stage: FailureStage::Install,
                    version: Some(failed_version),
                    details,
                });
            } else {
                self.update = None;
                self.state = Some(if was_checking {
                    UpdateState::Checking
                } else {
                    UpdateState::Idle
                });
                self.recheck_requested = true;
                if let Some(schedule) = &mut self.schedule {
                    schedule.check_now(now);
                }
            }
        }
        true
    }

    fn begin_download(
        &mut self,
        manual: bool,
        now: Instant,
    ) -> Option<(Update, u64, UpdateSource)> {
        if manual {
            self.pending_manual = true;
        }
        if self.checking {
            if manual {
                self.state = Some(UpdateState::Checking);
            }
            return None;
        }
        if manual && self.state().may_cancel() {
            self.download_manual = true;
            self.pending_manual = false;
            return None;
        }
        let update = self
            .update
            .clone()
            .filter(|_| self.state().may_download() || (manual && self.state().may_restart()))?;
        if !manual
            && (!self.automatic.may_start(&update.version, now)
                || self.download_manual
                || self.pending_manual
                || self.install_failure.as_deref() == Some(update.version.as_str())
                || matches!(
                    self.state(),
                    UpdateState::Failed {
                        stage: FailureStage::Install,
                        ..
                    }
                ))
        {
            return None;
        }
        if manual {
            self.automatic.resume(&update.version);
            self.pending_manual = false;
        }
        self.generation += 1;
        self.download_manual = manual;
        self.install_on_quit = false;
        self.state = Some(UpdateState::Downloading {
            version: update.version.clone(),
            details: release_details(&update),
            downloaded: 0,
            total: None,
        });
        Some((update, self.generation, self.source))
    }

    fn retry_deadline(&self) -> Option<Instant> {
        if !self.checking
            && self.automatic.enabled
            && !self.download_manual
            && matches!(
                self.state(),
                UpdateState::Failed {
                    stage: FailureStage::Download,
                    ..
                }
            )
        {
            self.automatic.retry_at
        } else {
            None
        }
    }

    fn arm_restart(&mut self, generation: u64) -> bool {
        if generation != self.generation || !self.state().may_restart() {
            return false;
        }
        self.restart_after_install = true;
        true
    }

    /// Returns `Some(relaunch_after_install)` when the exiting process is
    /// authorized to install a prepared update, or `None` when it must not.
    ///
    /// `force_relaunch` (set when a user reopened MailX during an irreversible
    /// ordinary quit) must never authorize installing an update whose
    /// `install_on_quit` was disabled; it only requests relaunching when an
    /// authorized install does run.
    fn exit_install_plan(&self, force_relaunch: bool) -> Option<bool> {
        let may_install = self.restart_after_install || self.install_on_quit;
        if !self.state().may_restart() || !may_install {
            return None;
        }
        Some(self.restart_after_install || force_relaunch)
    }

    fn cancel_download(&mut self, pause: bool) {
        if !self.state().may_cancel() {
            return;
        }
        self.generation += 1;
        if let Some(task) = self.download.take() {
            task.abort();
        }
        self.state = Some(match &self.update {
            Some(update) => {
                if pause {
                    self.automatic.pause(&update.version);
                }
                UpdateState::Available {
                    version: update.version.clone(),
                    details: release_details(update),
                }
            }
            None => UpdateState::Idle,
        });
        self.download_manual = false;
        self.pending_manual = false;
        self.install_on_quit = false;
    }
}

#[derive(Clone, Default)]
pub(crate) struct UpdaterState(
    Arc<Mutex<Inner>>,
    Arc<tokio::sync::Notify>,
    Arc<tokio::sync::OnceCell<()>>,
);

impl UpdaterState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn snapshot(&self) -> UpdateState {
        self.lock().state()
    }

    fn report(&self, app: &AppHandle) -> Snapshot {
        snapshot(app, &self.lock())
    }
}

fn can_install(app: &AppHandle) -> bool {
    #[cfg(target_os = "linux")]
    {
        !crate::storage_location::PORTABLE_BUILD && app.env().appimage.is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app;
        !crate::storage_location::PORTABLE_BUILD
            && cfg!(any(target_os = "macos", target_os = "windows"))
    }
}

fn snapshot(app: &AppHandle, inner: &Inner) -> Snapshot {
    Snapshot {
        can_install: can_install(app),
        install_on_quit: inner.install_on_quit && inner.state().may_restart(),
        installed_update_version: inner.installed_update_version.clone(),
        installed_update: inner.installed_update.clone(),
        state: inner.state(),
    }
}

/// Publish while holding the state lock so progress and cancellation cannot
/// deliver obsolete state after a newer transition.
fn emit(app: &AppHandle, state: &UpdaterState) {
    let inner = state.lock();
    let _ = app.emit_to(
        EventTarget::webview_window(MAIN_WINDOW),
        STATE_EVENT,
        snapshot(app, &inner),
    );
}

fn release_details(update: &Update) -> ReleaseDetails {
    ReleaseDetails {
        current: update.current_version.clone(),
        notes: cap_notes(update.body.clone()),
        date: update.date.map(|date| date.unix_timestamp()),
    }
}

/// Called after the atomic settings write. Revisions prevent an older async
/// settings read from undoing a switch the user has just changed.
pub(crate) fn settings_changed(app: &AppHandle, settings: &SettingsSnapshot) {
    let Some(state) = app.try_state::<UpdaterState>() else {
        return;
    };
    if !state.lock().apply_settings(
        settings.revision,
        settings.settings.general.auto_update,
        settings.settings.general.update_source,
        Instant::now(),
    ) {
        return;
    }
    emit(app, &state);
    state.1.notify_one();
}

async fn initialize(app: &AppHandle, state: &UpdaterState) {
    state
        .2
        .get_or_init(|| async {
            let cache = state.lock().cache.clone();
            let current = app.package_info().version.to_string();
            let recovery = tauri::async_runtime::spawn_blocking(move || {
                cache.and_then(|cache| cache.recover_installation(&current).ok().flatten())
            })
            .await
            .ok()
            .flatten();
            match recovery {
                Some(InstallRecovery::Failed(failure)) => {
                    let mut inner = state.lock();
                    inner.install_failure = Some(failure.version.clone());
                    inner.state = Some(UpdateState::Failed {
                        stage: FailureStage::Install,
                        version: Some(failure.version),
                        details: Some(failure.details),
                    });
                }
                Some(InstallRecovery::Installed {
                    attempt,
                    acknowledged,
                }) => {
                    let mut inner = state.lock();
                    if !acknowledged {
                        inner.installed_update_version = Some(attempt.version.clone());
                    }
                    inner.installed_update = Some(InstalledUpdate {
                        version: attempt.version,
                        details: attempt.details,
                    });
                }
                None => {}
            }
        })
        .await;
}

async fn refresh_settings(app: &AppHandle) {
    if let Ok(settings) = app
        .state::<DesktopState>()
        .settings(|store| store.get())
        .await
    {
        settings_changed(app, &settings);
    }
}

fn same_update(a: &Update, b: &Update) -> bool {
    a.version == b.version
        && same_release_asset_url(a.download_url.as_str(), b.download_url.as_str())
        && a.signature == b.signature
}

async fn check_with_fallback(app: &AppHandle, source: UpdateSource) -> Result<Option<Update>, ()> {
    for endpoint in check_endpoints(source) {
        let Ok(url) = tauri::Url::parse(endpoint) else {
            continue;
        };
        let Ok(updater) = app
            .updater_builder()
            .endpoints(vec![url])
            .and_then(|builder| builder.timeout(CHECK_ATTEMPT_TIMEOUT).build())
        else {
            continue;
        };
        if let Ok(result) = updater.check().await {
            return Ok(result);
        }
    }
    Err(())
}

async fn await_with_stall_timeout<T, E, Fut>(
    fut: Fut,
    mut progress_rx: tokio::sync::mpsc::Receiver<()>,
    stall_timeout: Duration,
) -> Option<Result<T, E>>
where
    Fut: Future<Output = Result<T, E>>,
{
    let mut fut = pin!(fut);
    loop {
        tokio::select! {
            result = &mut fut => return Some(result),
            progress = tokio::time::timeout(stall_timeout, progress_rx.recv()) => match progress {
                Ok(Some(())) => continue,
                Ok(None) => return Some(fut.await),
                Err(_) => return None,
            },
        }
    }
}

async fn run_check(app: &AppHandle, state: &UpdaterState, manual: bool) {
    initialize(app, state).await;
    refresh_settings(app).await;
    let (generation, previous, source, cancel_rx) = {
        let mut inner = state.lock();
        let may_start = inner.state().may_check()
            || (inner.recheck_requested && matches!(inner.state(), UpdateState::Checking));
        if inner.checking || !may_start || crate::compose::is_quitting(app) {
            return;
        }
        // A manual check of a prepared update opens its details immediately.
        if manual && inner.state().may_restart() {
            return;
        }
        inner.checking = true;
        inner.recheck_requested = false;
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        inner.check_cancel = Some(cancel_tx);
        let current_state = inner.state();
        let previous = if matches!(current_state, UpdateState::Checking) {
            UpdateState::Idle
        } else {
            current_state
        };
        if manual
            || matches!(
                previous,
                UpdateState::Idle
                    | UpdateState::Failed {
                        stage: FailureStage::Check,
                        ..
                    }
            )
        {
            inner.state = Some(UpdateState::Checking);
        }
        (inner.generation, previous, inner.source, cancel_rx)
    };
    emit(app, state);
    let Some(checked) = (tokio::select! {
        result = check_with_fallback(app, source) => Some(result),
        _ = cancel_rx => None,
    }) else {
        return;
    };
    let cached = if can_install(app) {
        match &checked {
            Ok(Some(update)) => {
                let cache = state.lock().cache.clone();
                let update = update.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    cache.and_then(|cache| cache.load(&update).ok().flatten())
                })
                .await
                .ok()
                .flatten()
            }
            _ => None,
        }
    } else {
        None
    };
    {
        let mut inner = state.lock();
        if inner.generation != generation {
            return;
        }
        inner.checking = false;
        inner.check_cancel = None;
        if inner.restart_after_install || crate::compose::is_quitting(app) {
            if matches!(inner.state(), UpdateState::Checking) {
                inner.state = Some(previous);
            }
            return;
        }
        if let Some(schedule) = &mut inner.schedule {
            schedule.record_check(Instant::now(), manual, checked.is_ok());
        }
        match checked {
            Ok(Some(mut update)) if is_newer(&update.current_version, &update.version) => {
                update.timeout = Some(DOWNLOAD_TIMEOUT);
                let same = inner
                    .update
                    .as_ref()
                    .is_some_and(|old| same_update(old, &update));
                let install_failed =
                    inner.install_failure.as_deref() == Some(update.version.as_str());
                if !same {
                    inner.generation += 1;
                    inner.automatic.reset_attempts();
                    inner.package = None;
                    inner.download_manual = false;
                    inner.install_on_quit = false;
                }
                let details = release_details(&update);
                inner.state = Some(if install_failed {
                    UpdateState::Failed {
                        stage: FailureStage::Install,
                        version: Some(update.version.clone()),
                        details: Some(details),
                    }
                } else if same && inner.package.is_some() && previous.may_restart() {
                    previous
                } else if inner.automatic.is_paused(&update.version) {
                    UpdateState::Available {
                        version: update.version.clone(),
                        details,
                    }
                } else if let Some(cached) = cached {
                    inner.package = Some(Arc::new(cached.bytes));
                    inner.download_manual = cached.manual;
                    inner.install_on_quit = cached.manual || inner.automatic.enabled;
                    UpdateState::Ready {
                        version: update.version.clone(),
                        details,
                    }
                } else if same
                    && matches!(
                        previous,
                        UpdateState::Failed {
                            stage: FailureStage::Download,
                            ..
                        }
                    )
                {
                    previous
                } else {
                    UpdateState::Available {
                        version: update.version.clone(),
                        details,
                    }
                });
                inner.update = Some(update);
            }
            Ok(_) => {
                // A withdrawn release must not remain armed for quit-time install.
                inner.generation += 1;
                inner.update = None;
                inner.pending_manual = false;
                inner.install_failure = None;
                inner.package = None;
                inner.install_on_quit = false;
                inner.automatic.reset_attempts();
                inner.state = Some(UpdateState::Idle);
                if let Some(cache) = &inner.cache {
                    let _ = cache.clear();
                }
            }
            Err(()) => {
                let explicit = manual || inner.pending_manual;
                inner.pending_manual = false;
                inner.state = Some(if explicit {
                    inner.install_on_quit = false;
                    UpdateState::Failed {
                        stage: FailureStage::Check,
                        version: None,
                        details: None,
                    }
                } else if matches!(
                    previous,
                    UpdateState::Idle
                        | UpdateState::Failed {
                            stage: FailureStage::Check,
                            ..
                        }
                ) {
                    UpdateState::Idle
                } else {
                    previous
                });
            }
        }
    }
    // Do not emit Available just before an automatic download: that would
    // produce an unnecessary "new version" notification.
    maybe_download(app, state);
    emit(app, state);
    state.1.notify_one();
}

fn retryable(error: &tauri_plugin_updater::Error) -> bool {
    matches!(
        error,
        tauri_plugin_updater::Error::Reqwest(_) | tauri_plugin_updater::Error::Network(_)
    )
}

enum DownloadResult {
    Completed(Box<Update>, Vec<u8>),
    Failed { retryable: bool },
    PausedForQuit,
}

async fn run_download(
    app: AppHandle,
    state: UpdaterState,
    update: Update,
    generation: u64,
    source: UpdateSource,
) {
    let version = update.version.clone();
    let details = release_details(&update);
    let cached = {
        let state = state.clone();
        let update = update.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let inner = state.lock();
            if inner.generation != generation {
                return None;
            }
            inner
                .cache
                .as_ref()
                .and_then(|cache| cache.load(&update).ok().flatten())
        })
        .await
        .ok()
        .flatten()
    };
    if state.lock().generation != generation {
        return;
    }
    let result = match cached {
        Some(cached) => DownloadResult::Completed(Box::new(update.clone()), cached.bytes),
        None => {
            let candidates = download_candidates(source, update.download_url.as_str());
            let mut outcome = DownloadResult::Failed { retryable: false };
            let mut any_retryable = false;
            for (attempt_index, candidate_url) in candidates.into_iter().enumerate() {
                if state.lock().generation != generation {
                    return;
                }
                if crate::compose::is_quitting(&app) {
                    outcome = DownloadResult::PausedForQuit;
                    break;
                }
                let Ok(parsed_url) = tauri::Url::parse(&candidate_url) else {
                    continue;
                };
                if attempt_index > 0 {
                    {
                        let mut inner = state.lock();
                        if inner.generation != generation {
                            return;
                        }
                        inner.state = Some(UpdateState::Downloading {
                            version: version.clone(),
                            details: details.clone(),
                            downloaded: 0,
                            total: None,
                        });
                    }
                    emit(&app, &state);
                }
                let mut candidate = update.clone();
                candidate.download_url = parsed_url;
                candidate.timeout = Some(DOWNLOAD_TIMEOUT);
                let (progress_tx, progress_rx) = tokio::sync::mpsc::channel::<()>(16);
                let progress = {
                    let app = app.clone();
                    let state = state.clone();
                    let version = version.clone();
                    let details = details.clone();
                    let mut downloaded = 0_u64;
                    let mut last_emit = None;
                    let mut last_percent = None;
                    move |chunk: usize, total: Option<u64>| {
                        if chunk > 0 {
                            let _ = progress_tx.try_send(());
                        }
                        downloaded += chunk as u64;
                        let percent = total
                            .filter(|total| *total > 0)
                            .map(|total| downloaded.saturating_mul(100) / total);
                        let now = Instant::now();
                        if !progress_due(last_emit, now, last_percent, percent) {
                            return;
                        }
                        last_emit = Some(now);
                        last_percent = percent;
                        {
                            let mut inner = state.lock();
                            if inner.generation != generation {
                                return;
                            }
                            inner.state = Some(UpdateState::Downloading {
                                version: version.clone(),
                                details: details.clone(),
                                downloaded,
                                total,
                            });
                        }
                        emit(&app, &state);
                    }
                };
                match await_with_stall_timeout(
                    candidate.download(progress, || {}),
                    progress_rx,
                    DOWNLOAD_STALL_TIMEOUT,
                )
                .await
                {
                    Some(Ok(bytes)) => {
                        outcome = DownloadResult::Completed(Box::new(candidate), bytes);
                        break;
                    }
                    Some(Err(error)) => {
                        any_retryable |= retryable(&error);
                        outcome = DownloadResult::Failed {
                            retryable: any_retryable,
                        };
                    }
                    None => {
                        any_retryable = true;
                        outcome = DownloadResult::Failed { retryable: true };
                    }
                }
            }
            outcome
        }
    };
    // Persist and publish as a single guarded completion. Cancellation cannot
    // leave a late disk commit that gets restored as an accepted update.
    let task_state = state.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        let mut inner = task_state.lock();
        if inner.generation != generation {
            return;
        }
        let manual = inner.download_manual;
        inner.download = None;
        match result {
            DownloadResult::PausedForQuit => {
                inner.download_manual = false;
                inner.install_on_quit = false;
                inner.state = Some(UpdateState::Available { version, details });
            }
            DownloadResult::Completed(downloaded_update, bytes) => {
                let stored = inner.cache.as_ref().ok_or(()).and_then(|cache| {
                    cache
                        .store(&downloaded_update, &bytes, manual)
                        .map_err(|_| ())?;
                    cache.clear_failure().map_err(|_| ())
                });
                inner.state = Some(match stored {
                    Ok(()) => {
                        inner.install_failure = None;
                        inner.update = Some(*downloaded_update);
                        inner.package = Some(Arc::new(bytes));
                        inner.install_on_quit = manual || inner.automatic.enabled;
                        inner.automatic.reset_attempts();
                        UpdateState::Ready { version, details }
                    }
                    Err(()) => {
                        inner.install_on_quit = false;
                        if !manual {
                            inner.automatic.failed(Instant::now(), false);
                        }
                        UpdateState::Failed {
                            stage: FailureStage::Download,
                            version: Some(version),
                            details: Some(details),
                        }
                    }
                });
            }
            DownloadResult::Failed { retryable } => {
                inner.install_on_quit = false;
                if !manual {
                    inner.automatic.failed(Instant::now(), retryable);
                }
                inner.state = Some(UpdateState::Failed {
                    stage: FailureStage::Download,
                    version: Some(version),
                    details: Some(details),
                });
            }
        }
    })
    .await;
    emit(&app, &state);
    state.1.notify_one();
}

/// Returns true when a download was started (or a prepared package was armed).
fn start_download(app: &AppHandle, state: &UpdaterState, manual: bool) -> bool {
    if !can_install(app) || crate::compose::is_quitting(app) {
        return false;
    }
    let mut inner = state.lock();
    let Some((update, generation, source)) = inner.begin_download(manual, Instant::now()) else {
        return false;
    };
    inner.download = Some(tauri::async_runtime::spawn(run_download(
        app.clone(),
        state.clone(),
        update,
        generation,
        source,
    )));
    true
}

fn maybe_download(app: &AppHandle, state: &UpdaterState) {
    if state.lock().pending_manual {
        start_download(app, state, true);
        return;
    }
    let allowed = {
        let inner = state.lock();
        inner.update.as_ref().is_some_and(|update| {
            inner.automatic.may_start(&update.version, Instant::now())
                && matches!(
                    inner.state(),
                    UpdateState::Available { .. }
                        | UpdateState::Failed {
                            stage: FailureStage::Download,
                            ..
                        }
                )
                && !inner.download_manual
        })
    };
    if allowed {
        start_download(app, state, false);
    }
}

fn cancel_download(app: &AppHandle, state: &UpdaterState) {
    state.lock().cancel_download(true);
    emit(app, state);
    state.1.notify_one();
}

fn install_downloaded(state: &UpdaterState, force_relaunch: bool) -> Option<bool> {
    let (update, package, cache, relaunch) = {
        let inner = state.lock();
        let relaunch = inner.exit_install_plan(force_relaunch)?;
        let (Some(update), Some(package), Some(cache)) =
            (&inner.update, &inner.package, &inner.cache)
        else {
            return None;
        };
        (update.clone(), package.clone(), cache.clone(), relaunch)
    };
    // Windows may exit inside install and invoke cleanup callbacks. Do not hold
    // the updater lock across the plugin, and record the attempt beforehand.
    if cache
        .mark_install_attempt(&update.version, &release_details(&update))
        .is_err()
    {
        return None;
    }
    update
        .restart_after_install(relaunch)
        .install(package.as_slice())
        .is_ok()
        .then_some(relaunch)
}

pub(crate) fn is_restart_armed(app: &AppHandle) -> bool {
    app.try_state::<UpdaterState>()
        .is_some_and(|state| state.lock().restart_after_install)
}

pub(crate) fn on_exit(app: &AppHandle, force_relaunch: bool, relaunch_env: Option<&tauri::Env>) {
    let Some(state) = app.try_state::<UpdaterState>() else {
        return;
    };
    if can_install(app) && install_downloaded(&state, force_relaunch) == Some(true) {
        let default_env = app.env();
        tauri::process::restart(relaunch_env.unwrap_or(&default_env));
    }
}

pub(crate) fn cancel_restart(app: &AppHandle) {
    if let Some(state) = app.try_state::<UpdaterState>() {
        state.lock().restart_after_install = false;
        state.1.notify_one();
    }
}

pub(crate) fn start_scheduler(app: &AppHandle) {
    let state = app.state::<UpdaterState>().inner().clone();
    {
        let mut inner = state.lock();
        if inner.scheduler_started {
            return;
        }
        inner.scheduler_started = true;
        inner.cache = app.state::<DesktopState>().data_dir().ok().map(Cache::new);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        refresh_settings(&app).await;
        initialize(&app, &state).await;
        emit(&app, &state);
        {
            let mut inner = state.lock();
            inner
                .schedule
                .get_or_insert_with(|| CheckSchedule::new(Instant::now()));
        }
        loop {
            let (next_check, retry_at) = {
                let inner = state.lock();
                let next_check = inner
                    .schedule
                    .as_ref()
                    .map_or_else(Instant::now, CheckSchedule::next_at);
                let retry_at = if crate::compose::is_quitting(&app) {
                    None
                } else {
                    inner.retry_deadline()
                };
                (next_check, retry_at)
            };
            let wake_at = retry_at.map_or(next_check, |retry| retry.min(next_check));
            tokio::select! {
                _ = tokio::time::sleep_until(wake_at.into()) => {},
                _ = state.1.notified() => {},
            }
            let recheck = {
                let mut inner = state.lock();
                std::mem::take(&mut inner.recheck_requested)
            };
            if recheck || Instant::now() >= next_check {
                run_check(&app, &state, false).await;
                if let Some(schedule) = &mut state.lock().schedule {
                    schedule.advance_if_due(Instant::now());
                }
            } else {
                maybe_download(&app, &state);
                emit(&app, &state);
            }
        }
    });
}

/// A restart is refused while a message is being handed to the SMTP server.
async fn refuse_reason(state: &DesktopState, updater: &UpdaterState) -> Option<Refusal> {
    if !updater.snapshot().may_restart() {
        return Some(Refusal::NothingReady);
    }
    let sending = state
        .run(|core| core.list_outbox(None, true))
        .await
        .map(|items| items.iter().any(|item| item.state == OutboxState::Sending))
        // An unreadable outbox is not a reason to trap the user.
        .unwrap_or(false);
    sending.then_some(Refusal::Sending)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AcknowledgeInstalledArgs {
    version: String,
}

#[tauri::command]
pub(crate) async fn updater_get_state(
    window: WebviewWindow,
    updater: State<'_, UpdaterState>,
    request: tauri::ipc::Request<'_>,
) -> Result<mailx_core::ApiResult<Snapshot>, ()> {
    let args =
        authorize(&window, "updater_get_state").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => {
            initialize(window.app_handle(), &updater).await;
            Ok(updater.report(window.app_handle()))
        }
        Err(error) => Err(error),
    }))
}

/// Acknowledge only the version actually presented by the main window.
#[tauri::command]
pub(crate) async fn updater_acknowledge_installed(
    window: WebviewWindow,
    updater: State<'_, UpdaterState>,
    request: tauri::ipc::Request<'_>,
) -> Result<mailx_core::ApiResult<()>, ()> {
    let args = authorize(&window, "updater_acknowledge_installed")
        .and_then(|_| parse::<AcknowledgeInstalledArgs>(request.body()));
    let args = match args {
        Ok(args) => args,
        Err(error) => return Ok(respond(Err(error))),
    };
    let state = updater.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut inner = state.lock();
        if inner.installed_update_version.as_deref() != Some(args.version.as_str()) {
            return Ok(false);
        }
        if let Some(cache) = &inner.cache {
            cache
                .acknowledge_installed()
                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        }
        inner.installed_update_version = None;
        Ok(true)
    })
    .await
    .unwrap_or_else(|_| Err(AppError::new(ErrorCode::Internal)));
    if matches!(result, Ok(true)) {
        emit(window.app_handle(), &updater);
    }
    Ok(respond(result.map(|_| ())))
}

#[tauri::command]
pub(crate) async fn updater_check(
    window: WebviewWindow,
    updater: State<'_, UpdaterState>,
    request: tauri::ipc::Request<'_>,
) -> Result<mailx_core::ApiResult<Snapshot>, ()> {
    let args = authorize(&window, "updater_check").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => {
            run_check(window.app_handle(), &updater, true).await;
            Ok(updater.report(window.app_handle()))
        }
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn updater_download(
    window: WebviewWindow,
    updater: State<'_, UpdaterState>,
    request: tauri::ipc::Request<'_>,
) -> Result<mailx_core::ApiResult<Snapshot>, ()> {
    let args =
        authorize(&window, "updater_download").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Err(error) => Err(error),
        Ok(_) if !can_install(window.app_handle()) => Err(AppError::new(ErrorCode::Unsupported)),
        Ok(_) => {
            start_download(window.app_handle(), &updater, true);
            let needs_check = {
                let inner = updater.lock();
                inner.pending_manual && !inner.checking
            };
            if needs_check {
                run_check(window.app_handle(), &updater, true).await;
            }
            emit(window.app_handle(), &updater);
            Ok(updater.report(window.app_handle()))
        }
    }))
}

#[tauri::command]
pub(crate) async fn updater_cancel(
    window: WebviewWindow,
    updater: State<'_, UpdaterState>,
    request: tauri::ipc::Request<'_>,
) -> Result<mailx_core::ApiResult<Snapshot>, ()> {
    let args =
        authorize(&window, "updater_cancel").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(args.map(|_| {
        cancel_download(window.app_handle(), &updater);
        updater.report(window.app_handle())
    })))
}

/// Quits through the graceful path (composers save first); `on_exit` then
/// installs and relaunches.
#[tauri::command]
pub(crate) async fn updater_restart(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    updater: State<'_, UpdaterState>,
    request: tauri::ipc::Request<'_>,
) -> Result<mailx_core::ApiResult<Snapshot>, ()> {
    let args =
        authorize(&window, "updater_restart").and_then(|_| parse::<EmptyArgs>(request.body()));
    let generation = updater.lock().generation;
    let result = match args {
        Err(error) => Err(error),
        Ok(_) if !can_install(window.app_handle()) => Err(AppError::new(ErrorCode::Unsupported)),
        Ok(_) => match refuse_reason(&state, &updater).await {
            Some(Refusal::NothingReady) => Err(AppError::validation("nothing to install")),
            Some(Refusal::Sending) => Err(AppError::new(ErrorCode::AlreadySending)),
            None => {
                if !updater.lock().arm_restart(generation) {
                    return Ok(respond(Err(AppError::validation("update changed"))));
                }
                if !crate::compose::try_request_quit(window.app_handle()) {
                    updater.lock().restart_after_install = false;
                    return Ok(respond(Err(AppError::new(ErrorCode::Conflict))));
                }
                Ok(updater.report(window.app_handle()))
            }
        },
    };
    Ok(respond(result))
}

#[cfg(test)]
mod tests;
