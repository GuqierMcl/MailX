//! Desktop update preparation, notification and graceful quit-time installation.
//! The host owns scheduling even when the main window is hidden. Only complete,
//! signature-verified packages are persisted; a fresh manifest gates cache reuse.

use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use mailx_core::updater::{UpdaterProxy, UpdaterRoute, UpdaterTargetRoute};
use mailx_core::{
    AppError, DefaultNetworkRoute, E2eeSyncChanged, ErrorCode, OutboxState, SettingsSnapshot,
    UpdateSource,
};
use serde::Deserialize;
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, EventTarget, Manager, State, WebviewWindow};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::commands::{EmptyArgs, authorize, parse, respond};
use crate::state::DesktopState;
use crate::window_chrome::MAIN_WINDOW;

mod cache;
mod policy;
mod socks_bridge;

use cache::{Cache, CachedPackage, InstallRecovery};
#[cfg(test)]
use policy::next_wait;
use policy::{
    AutomaticDownload, CHECK_ATTEMPT_TIMEOUT, CheckSchedule, DOWNLOAD_STALL_TIMEOUT,
    DOWNLOAD_TIMEOUT, FailureStage, InstalledUpdate, ReleaseDetails, Snapshot, UpdateState,
    cap_notes, check_endpoints, download_candidates, is_newer, progress_due,
    same_release_asset_url,
};
use socks_bridge::SocksBridge;

pub(crate) const STATE_EVENT: &str = "mailx://updater-state";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    NothingReady,
    Sending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RouteChangePlan {
    restart_download: Option<bool>,
    notify_scheduler: bool,
}

#[derive(Default)]
struct Inner {
    state: Option<UpdateState>,
    update: Option<Update>,
    package: Option<Arc<Vec<u8>>>,
    cache: Option<Cache>,
    download: Option<JoinHandle<()>>,
    check_cancel: Option<tokio::sync::oneshot::Sender<()>>,
    check_manual: bool,
    pre_check_state: Option<UpdateState>,
    generation: u64,
    checking: bool,
    pending_manual: bool,
    download_manual: bool,
    install_on_quit: bool,
    restart_after_install: bool,
    scheduler_started: bool,
    settings_revision: Option<u64>,
    source: UpdateSource,
    network_route_setting: Option<DefaultNetworkRoute>,
    resolved_route: Option<UpdaterRoute>,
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
                self.check_manual = false;
                self.pre_check_state = None;
                self.state = Some(UpdateState::Failed {
                    stage: FailureStage::Install,
                    version: Some(failed_version),
                    details,
                });
            } else {
                self.update = None;
                self.pre_check_state = was_checking.then_some(UpdateState::Idle);
                if !was_checking {
                    self.check_manual = false;
                }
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

    fn apply_updater_route(&mut self, route: UpdaterRoute, now: Instant) -> RouteChangePlan {
        let Some(current) = self.resolved_route.as_ref() else {
            self.resolved_route = Some(route);
            return RouteChangePlan {
                restart_download: None,
                notify_scheduler: false,
            };
        };
        if current == &route {
            return RouteChangePlan {
                restart_download: None,
                notify_scheduler: false,
            };
        }
        let was_blocked = current.is_blocked();
        let now_usable = !route.is_blocked();
        self.resolved_route = Some(route);
        if self.state().may_restart() {
            return RouteChangePlan {
                restart_download: None,
                notify_scheduler: false,
            };
        }
        self.automatic.reset_attempts();
        if self.state().may_cancel() {
            let was_manual = self.download_manual;
            self.cancel_download(false);
            let restart_download = (was_manual || self.automatic.enabled).then_some(was_manual);
            return RouteChangePlan {
                restart_download,
                notify_scheduler: true,
            };
        }
        if self.checking || matches!(self.state(), UpdateState::Checking) {
            if let Some(cancel) = self.check_cancel.take() {
                let _ = cancel.send(());
            }
            self.generation += 1;
            self.checking = false;
            self.recheck_requested = true;
            if let Some(schedule) = &mut self.schedule {
                schedule.check_now(now);
            }
            return RouteChangePlan {
                restart_download: None,
                notify_scheduler: true,
            };
        }
        if was_blocked
            && now_usable
            && self.download_manual
            && matches!(
                self.state(),
                UpdateState::Failed {
                    stage: FailureStage::Download,
                    ..
                }
            )
        {
            return RouteChangePlan {
                restart_download: Some(true),
                notify_scheduler: true,
            };
        }
        if matches!(
            self.state(),
            UpdateState::Failed {
                stage: FailureStage::Check,
                ..
            }
        ) {
            self.recheck_requested = true;
            if let Some(schedule) = &mut self.schedule {
                schedule.check_now(now);
            }
        }
        RouteChangePlan {
            restart_download: None,
            notify_scheduler: true,
        }
    }

    fn can_begin_check(&self) -> bool {
        !self.checking
            && (self.state().may_check() || matches!(self.state(), UpdateState::Checking))
    }

    fn schedule_is_due(&self, now: Instant) -> bool {
        self.schedule
            .as_ref()
            .is_some_and(|schedule| now >= schedule.next_at())
    }

    fn prepare_check_attempt(&mut self, manual: bool, quitting: bool) -> bool {
        if quitting {
            self.recheck_requested = false;
            if !self.checking && matches!(self.state(), UpdateState::Checking) {
                self.check_manual = false;
                self.state = Some(self.pre_check_state.take().unwrap_or(UpdateState::Idle));
            }
            return false;
        }
        if self.checking {
            if manual && !self.state().may_restart() {
                self.check_manual = true;
                self.state = Some(UpdateState::Checking);
            }
            return false;
        }
        if !self.can_begin_check() {
            // A concurrent transition moved into a non-checkable state such as
            // Downloading; drop the stale recheck flag so the scheduler stays idle.
            self.recheck_requested = false;
            return false;
        }
        if manual && self.state().may_restart() {
            self.recheck_requested = false;
            return false;
        }
        true
    }

    fn begin_check(
        &mut self,
        manual: bool,
        only_if_needed: bool,
        now: Instant,
    ) -> Option<(u64, UpdateSource, tokio::sync::oneshot::Receiver<()>)> {
        if self.checking {
            if manual && !self.state().may_restart() {
                self.check_manual = true;
                self.state = Some(UpdateState::Checking);
            }
            return None;
        }
        if !self.can_begin_check() {
            self.recheck_requested = false;
            return None;
        }
        // A manual check of a prepared update opens its details immediately.
        if manual && self.state().may_restart() {
            self.recheck_requested = false;
            return None;
        }
        if only_if_needed && !manual && !self.recheck_requested && !self.schedule_is_due(now) {
            return None;
        }
        let effective_manual = manual || self.check_manual;
        self.check_manual = effective_manual;
        let previous = match &self.pre_check_state {
            Some(saved) => saved.clone(),
            None => {
                let current_state = self.state();
                let prev = if matches!(current_state, UpdateState::Checking) {
                    UpdateState::Idle
                } else {
                    current_state
                };
                self.pre_check_state = Some(prev.clone());
                prev
            }
        };
        self.checking = true;
        self.recheck_requested = false;
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        self.check_cancel = Some(cancel_tx);
        if effective_manual
            || matches!(
                previous,
                UpdateState::Idle
                    | UpdateState::Failed {
                        stage: FailureStage::Check,
                        ..
                    }
            )
        {
            self.state = Some(UpdateState::Checking);
        }
        Some((self.generation, self.source, cancel_rx))
    }

    fn finish_check(
        &mut self,
        generation: u64,
        manual: bool,
        checked: Result<Option<Update>, ()>,
        cached: Option<CachedPackage>,
        abort_for_quit: bool,
        now: Instant,
    ) -> bool {
        if self.generation != generation {
            return false;
        }
        let effective_manual = std::mem::take(&mut self.check_manual) || manual;
        let previous = self.pre_check_state.take().unwrap_or(UpdateState::Idle);
        self.checking = false;
        self.check_cancel = None;
        if self.restart_after_install || abort_for_quit {
            if matches!(self.state(), UpdateState::Checking) {
                self.state = Some(previous);
            }
            return true;
        }
        if let Some(schedule) = &mut self.schedule {
            schedule.record_check(now, effective_manual, checked.is_ok());
        }
        match checked {
            Ok(Some(mut update)) if is_newer(&update.current_version, &update.version) => {
                update.timeout = Some(DOWNLOAD_TIMEOUT);
                let same = self
                    .update
                    .as_ref()
                    .is_some_and(|old| same_update(old, &update));
                let install_failed =
                    self.install_failure.as_deref() == Some(update.version.as_str());
                if !same {
                    self.generation += 1;
                    self.automatic.reset_attempts();
                    self.package = None;
                    self.download_manual = false;
                    self.install_on_quit = false;
                }
                let details = release_details(&update);
                self.state = Some(if install_failed {
                    UpdateState::Failed {
                        stage: FailureStage::Install,
                        version: Some(update.version.clone()),
                        details: Some(details),
                    }
                } else if same && self.package.is_some() && previous.may_restart() {
                    previous
                } else if self.automatic.is_paused(&update.version) {
                    UpdateState::Available {
                        version: update.version.clone(),
                        details,
                    }
                } else if let Some(cached) = cached {
                    self.package = Some(Arc::new(cached.bytes));
                    self.download_manual = cached.manual;
                    self.install_on_quit = cached.manual || self.automatic.enabled;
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
                self.update = Some(update);
            }
            Ok(_) => {
                // A withdrawn release must not remain armed for quit-time install.
                self.generation += 1;
                self.update = None;
                self.pending_manual = false;
                self.install_failure = None;
                self.package = None;
                self.install_on_quit = false;
                self.automatic.reset_attempts();
                self.state = Some(UpdateState::Idle);
                if let Some(cache) = &self.cache {
                    let _ = cache.clear();
                }
            }
            Err(()) => {
                let explicit = effective_manual || self.pending_manual;
                self.pending_manual = false;
                self.state = Some(if explicit {
                    self.install_on_quit = false;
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
        self.recheck_requested = false;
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

#[derive(Default)]
struct RouteSlotInner {
    route: UpdaterRoute,
    socks_bridges: Vec<(UpdaterProxy, Arc<SocksBridge>)>,
}

/// Shared dynamic route holder read by `configure_client` on every check and
/// cached `Update::download` attempt. Owns one loopback SOCKS5 bridge per
/// distinct SOCKS5 endpoint in the active route and prunes dead or superseded
/// bridges automatically.
#[derive(Clone, Default)]
pub(crate) struct UpdaterRouteSlot(Arc<Mutex<RouteSlotInner>>);

impl UpdaterRouteSlot {
    #[cfg(test)]
    pub(crate) fn new(route: UpdaterRoute) -> Self {
        Self(Arc::new(Mutex::new(RouteSlotInner {
            route,
            socks_bridges: Vec::new(),
        })))
    }

    fn lock(&self) -> MutexGuard<'_, RouteSlotInner> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn set(&self, route: UpdaterRoute) {
        let mut inner = self.lock();
        if inner.route != route {
            inner.route = route;
            inner.socks_bridges.clear();
        }
    }

    fn snapshot_with_bridges(&self) -> (UpdaterRoute, Vec<(UpdaterProxy, reqwest::Url)>) {
        let mut inner = self.lock();
        let route = inner.route.clone();
        let needed_socks = match &route {
            UpdaterRoute::Custom(proxy) if proxy.kind == mailx_core::ProxyKind::Socks5 => {
                if proxy.to_proxy_uri_string().is_some() {
                    vec![proxy.clone()]
                } else {
                    Vec::new()
                }
            }
            UpdaterRoute::System(snapshot) => snapshot.socks_proxies(),
            _ => Vec::new(),
        };
        inner
            .socks_bridges
            .retain(|(proxy, bridge)| bridge.is_alive() && needed_socks.contains(proxy));
        let mut bridge_urls = Vec::with_capacity(needed_socks.len());
        for proxy in needed_socks {
            if let Some((_, bridge)) = inner
                .socks_bridges
                .iter()
                .find(|(cached_proxy, _)| cached_proxy == &proxy)
            {
                bridge_urls.push((proxy, bridge.proxy_url().clone()));
                continue;
            }
            if let Some(bridge) = SocksBridge::spawn(&proxy) {
                let url = bridge.proxy_url().clone();
                inner.socks_bridges.push((proxy.clone(), bridge));
                bridge_urls.push((proxy, url));
            }
        }
        (route, bridge_urls)
    }

    #[cfg(test)]
    pub(crate) fn active_bridge_port(&self) -> Option<u16> {
        self.lock()
            .socks_bridges
            .iter()
            .find(|(_, bridge)| bridge.is_alive())
            .map(|(_, bridge)| bridge.local_port())
    }

    #[cfg(test)]
    pub(crate) fn stop_bridges_for_test(&self) {
        for (_, bridge) in &self.lock().socks_bridges {
            bridge.stop_for_test();
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct UpdaterState {
    inner: Arc<Mutex<Inner>>,
    notify: Arc<tokio::sync::Notify>,
    check_done: Arc<tokio::sync::Notify>,
    initialized: Arc<tokio::sync::OnceCell<()>>,
    route_slot: UpdaterRouteSlot,
    route_refresh: Arc<tokio::sync::Mutex<()>>,
}

impl UpdaterState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_route(&self, route: UpdaterRoute) {
        self.route_slot.set(route);
    }

    pub(crate) fn snapshot(&self) -> UpdateState {
        self.lock().state()
    }

    fn report(&self, app: &AppHandle) -> Snapshot {
        snapshot(app, &self.lock())
    }
}

struct CheckDoneGuard<'a>(&'a tokio::sync::Notify);

impl Drop for CheckDoneGuard<'_> {
    fn drop(&mut self) {
        self.0.notify_waiters();
    }
}

fn snapshot_is_stale(current_revision: Option<u64>, snapshot_revision: u64) -> bool {
    current_revision.is_some_and(|current| current > snapshot_revision)
}

pub(crate) fn should_refresh_on_e2ee_sync(changed: &E2eeSyncChanged) -> bool {
    changed.applied_records > 0 || changed.settings_revision.is_some()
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
    let (general_changed, route_changed) = {
        let mut inner = state.lock();
        let previous_route = inner.network_route_setting.clone();
        let general_changed = inner.apply_settings(
            settings.revision,
            settings.settings.general.auto_update,
            settings.settings.general.update_source,
            Instant::now(),
        );
        let route_changed = previous_route
            .as_ref()
            .is_none_or(|current| general_changed && current != &settings.settings.network.route);
        if general_changed || previous_route.is_none() {
            inner.network_route_setting = Some(settings.settings.network.route.clone());
        }
        (general_changed, route_changed)
    };
    if general_changed {
        emit(app, &state);
        state.notify.notify_one();
    }
    if route_changed {
        refresh_route_in_background(app);
    }
}

async fn load_monotonic_settings_and_route(
    app: &AppHandle,
    state: &UpdaterState,
) -> Result<(SettingsSnapshot, UpdaterRoute), ()> {
    for _ in 0..3 {
        let (snapshot, route) = app
            .state::<DesktopState>()
            .updater_settings_and_route()
            .await
            .map_err(|_| ())?;
        let current_revision = state.lock().settings_revision;
        if !snapshot_is_stale(current_revision, snapshot.revision) {
            return Ok((snapshot, route));
        }
    }
    Err(())
}

/// Refreshes the resolved global proxy route (including `SecretStore`
/// credentials and OS static proxy detection) in the background and aborts any
/// active non-ready transfer on the superseded route.
pub(crate) fn refresh_route_in_background(app: &AppHandle) {
    if app.try_state::<UpdaterState>().is_none() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<UpdaterState>() else {
            return;
        };
        let _guard = state.route_refresh.lock().await;
        let Ok((snapshot, route)) = load_monotonic_settings_and_route(&app, &state).await else {
            return;
        };
        state.set_route(route.clone());
        let (general_changed, plan) = {
            let mut inner = state.lock();
            let general_changed = inner.apply_settings(
                snapshot.revision,
                snapshot.settings.general.auto_update,
                snapshot.settings.general.update_source,
                Instant::now(),
            );
            if general_changed || inner.network_route_setting.is_none() {
                inner.network_route_setting = Some(snapshot.settings.network.route.clone());
            }
            let plan = inner.apply_updater_route(route, Instant::now());
            (general_changed, plan)
        };
        if let Some(manual) = plan.restart_download {
            start_download(&app, &state, manual);
        }
        if general_changed || plan.notify_scheduler {
            emit(&app, &state);
            state.notify.notify_one();
        }
    });
}

async fn initialize(app: &AppHandle, state: &UpdaterState) {
    state
        .initialized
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

async fn sync_settings_and_route_for_transfer(
    app: &AppHandle,
    state: &UpdaterState,
    for_download_generation: Option<u64>,
) -> UpdaterRoute {
    let _guard = state.route_refresh.lock().await;
    match load_monotonic_settings_and_route(app, state).await {
        Ok((snapshot, route)) => {
            let (general_changed, plan, effective_route) = {
                let mut inner = state.lock();
                if let Some(generation) = for_download_generation
                    && inner.generation != generation
                {
                    return inner.resolved_route.clone().unwrap_or(route);
                }
                state.set_route(route.clone());
                let general_changed = inner.apply_settings(
                    snapshot.revision,
                    snapshot.settings.general.auto_update,
                    snapshot.settings.general.update_source,
                    Instant::now(),
                );
                if general_changed || inner.network_route_setting.is_none() {
                    inner.network_route_setting = Some(snapshot.settings.network.route.clone());
                }
                let plan = if for_download_generation.is_some() {
                    inner.resolved_route = Some(route.clone());
                    RouteChangePlan {
                        restart_download: None,
                        notify_scheduler: false,
                    }
                } else {
                    inner.apply_updater_route(route.clone(), Instant::now())
                };
                (general_changed, plan, route)
            };
            if let Some(manual) = plan.restart_download {
                start_download(app, state, manual);
            }
            if general_changed || plan.notify_scheduler {
                emit(app, state);
                state.notify.notify_one();
            }
            effective_route
        }
        Err(()) => {
            let blocked = UpdaterRoute::Blocked;
            let plan = {
                let mut inner = state.lock();
                if let Some(generation) = for_download_generation
                    && inner.generation != generation
                {
                    return inner.resolved_route.clone().unwrap_or(blocked);
                }
                state.set_route(blocked.clone());
                if for_download_generation.is_some() {
                    inner.resolved_route = Some(blocked.clone());
                    RouteChangePlan {
                        restart_download: None,
                        notify_scheduler: false,
                    }
                } else {
                    inner.apply_updater_route(blocked.clone(), Instant::now())
                }
            };
            if let Some(manual) = plan.restart_download {
                start_download(app, state, manual);
            }
            if plan.notify_scheduler {
                emit(app, state);
                state.notify.notify_one();
            }
            blocked
        }
    }
}

fn fail_closed_proxy_url() -> reqwest::Url {
    // Port 0 fails immediately inside the OS socket layer without routing to
    // any loopback service (unlike `0.0.0.0:1`, which hits `127.0.0.1:1` on Unix).
    reqwest::Url::parse("http://127.0.0.1:0").expect("valid fail-closed URL")
}

fn fail_closed_client(client: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    // An invalid header value forces `ClientBuilder::build()` to fail before
    // opening any socket and without embedding any proxy credential text.
    client.no_proxy().user_agent("\0")
}

// WARNING: Never debug-log `ClientBuilder`, `Client`, or `reqwest::Proxy`
// values constructed here: they can carry proxy credentials or the local
// `SocksBridge` authentication token.
pub(crate) fn apply_route_to_client(
    client: reqwest::ClientBuilder,
    route_slot: &UpdaterRouteSlot,
) -> reqwest::ClientBuilder {
    let (route, bridge_urls) = route_slot.snapshot_with_bridges();
    let find_bridge = move |proxy: &UpdaterProxy| -> Option<reqwest::Url> {
        bridge_urls
            .iter()
            .find(|(cached, _)| cached == proxy)
            .map(|(_, url)| url.clone())
    };
    match route {
        UpdaterRoute::Blocked => fail_closed_client(client),
        UpdaterRoute::Direct => client.no_proxy(),
        UpdaterRoute::Custom(proxy) => {
            let client = client.no_proxy();
            if proxy.kind == mailx_core::ProxyKind::Socks5 {
                let Some(bridge_url) = find_bridge(&proxy) else {
                    return fail_closed_client(client);
                };
                return match reqwest::Proxy::all(bridge_url.as_str()) {
                    Ok(proxy) => client.proxy(proxy),
                    Err(_) => fail_closed_client(client),
                };
            }
            let Some(uri) = proxy.to_proxy_uri_string() else {
                return fail_closed_client(client);
            };
            match reqwest::Proxy::all(uri.as_str()) {
                Ok(proxy) => client.proxy(proxy),
                Err(_) => fail_closed_client(client),
            }
        }
        UpdaterRoute::System(snapshot) => {
            let client = client.no_proxy();
            if snapshot.is_empty() {
                return client;
            }
            let proxy = reqwest::Proxy::custom(move |url| match snapshot.resolve_for_url(url) {
                UpdaterTargetRoute::Direct => None,
                UpdaterTargetRoute::Proxy(proxy) if proxy.kind == mailx_core::ProxyKind::Socks5 => {
                    Some(find_bridge(&proxy).unwrap_or_else(fail_closed_proxy_url))
                }
                UpdaterTargetRoute::Proxy(proxy) => proxy
                    .to_proxy_uri_string()
                    .and_then(|uri| reqwest::Url::parse(uri.as_str()).ok())
                    .or_else(|| Some(fail_closed_proxy_url())),
                UpdaterTargetRoute::Blocked => Some(fail_closed_proxy_url()),
            });
            client.proxy(proxy)
        }
    }
}

fn build_updater(
    app: &AppHandle,
    endpoint: tauri::Url,
    timeout: Duration,
    route_slot: UpdaterRouteSlot,
) -> tauri_plugin_updater::Result<tauri_plugin_updater::Updater> {
    // Never pass credentials via `UpdaterBuilder::proxy(...)`: upstream logs
    // that URL with `log::debug!("using proxy {proxy}")`. Always disable
    // upstream proxy handling and inject `reqwest::Proxy` via `configure_client`.
    app.updater_builder()
        .endpoints(vec![endpoint])?
        .timeout(timeout)
        .no_proxy()
        .configure_client(move |client| apply_route_to_client(client, &route_slot))
        .build()
}

fn same_update(a: &Update, b: &Update) -> bool {
    a.version == b.version
        && same_release_asset_url(a.download_url.as_str(), b.download_url.as_str())
        && a.signature == b.signature
}

async fn check_with_fallback(
    app: &AppHandle,
    source: UpdateSource,
    route_slot: &UpdaterRouteSlot,
) -> Result<Option<Update>, ()> {
    for endpoint in check_endpoints(source) {
        let Ok(url) = tauri::Url::parse(endpoint) else {
            continue;
        };
        let Ok(updater) = build_updater(app, url, CHECK_ATTEMPT_TIMEOUT, route_slot.clone()) else {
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

#[allow(clippy::too_many_arguments)]
async fn run_check_with<
    IsQuitting,
    SyncRoute,
    SyncRouteFut,
    Check,
    CheckFut,
    LoadCache,
    LoadCacheFut,
    OnFinish,
>(
    state: &UpdaterState,
    manual: bool,
    only_if_needed: bool,
    is_quitting: IsQuitting,
    mut sync_route: SyncRoute,
    mut check: Check,
    mut load_cache: LoadCache,
    mut on_finish: OnFinish,
) where
    IsQuitting: Fn() -> bool,
    SyncRoute: FnMut() -> SyncRouteFut,
    SyncRouteFut: Future<Output = UpdaterRoute>,
    Check: FnMut(UpdateSource) -> CheckFut,
    CheckFut: Future<Output = Result<Option<Update>, ()>>,
    LoadCache: FnMut(Option<Update>) -> LoadCacheFut,
    LoadCacheFut: Future<Output = Option<CachedPackage>>,
    OnFinish: FnMut(),
{
    let _done_guard = CheckDoneGuard(&state.check_done);
    let mut current_manual = manual;
    let mut current_only_if_needed = only_if_needed;
    loop {
        if !state
            .lock()
            .prepare_check_attempt(current_manual, is_quitting())
        {
            return;
        }
        let route = sync_route().await;
        if is_quitting() {
            state.lock().prepare_check_attempt(current_manual, true);
            return;
        }
        let Some((generation, source, cancel_rx)) =
            state
                .lock()
                .begin_check(current_manual, current_only_if_needed, Instant::now())
        else {
            return;
        };
        on_finish();
        let Some(checked) = (if route.is_blocked() {
            Some(Err(()))
        } else {
            tokio::select! {
                result = check(source) => Some(result),
                _ = cancel_rx => None,
            }
        }) else {
            if is_quitting() {
                state.lock().prepare_check_attempt(current_manual, true);
                return;
            }
            let recheck = state.lock().recheck_requested;
            if recheck {
                current_manual = false;
                current_only_if_needed = true;
                continue;
            }
            return;
        };
        let cached = load_cache(checked.as_ref().ok().and_then(Clone::clone)).await;
        let applied = state.lock().finish_check(
            generation,
            current_manual,
            checked,
            cached,
            is_quitting(),
            Instant::now(),
        );
        if !applied {
            if is_quitting() {
                state.lock().prepare_check_attempt(current_manual, true);
                return;
            }
            let recheck = state.lock().recheck_requested;
            if recheck {
                current_manual = false;
                current_only_if_needed = true;
                continue;
            }
            return;
        }
        on_finish();
        state.notify.notify_one();
        return;
    }
}

async fn wait_for_pending_check<IsQuitting>(state: &UpdaterState, is_quitting: IsQuitting)
where
    IsQuitting: Fn() -> bool,
{
    while !is_quitting() {
        let done = state.check_done.notified();
        let mut done = pin!(done);
        done.as_mut().enable();
        let pending = {
            let inner = state.lock();
            inner.checking || inner.recheck_requested
        };
        if !pending {
            break;
        }
        done.await;
    }
}

async fn run_check(app: &AppHandle, state: &UpdaterState, manual: bool, only_if_needed: bool) {
    initialize(app, state).await;
    let route_slot = state.route_slot.clone();
    run_check_with(
        state,
        manual,
        only_if_needed,
        || crate::compose::is_quitting(app),
        || sync_settings_and_route_for_transfer(app, state, None),
        |source| check_with_fallback(app, source, &route_slot),
        |update| async move {
            if can_install(app)
                && let Some(update) = update
            {
                let cache = state.lock().cache.clone();
                return tauri::async_runtime::spawn_blocking(move || {
                    cache.and_then(|cache| cache.load(&update).ok().flatten())
                })
                .await
                .ok()
                .flatten();
            }
            None
        },
        || {
            // Skip emitting Available just before an automatic download starts.
            if !state.lock().checking {
                maybe_download(app, state);
            }
            emit(app, state);
        },
    )
    .await;
}

fn retryable(error: &tauri_plugin_updater::Error) -> bool {
    match error {
        tauri_plugin_updater::Error::Reqwest(err) => !err.is_builder(),
        tauri_plugin_updater::Error::Network(_) => true,
        _ => false,
    }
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
            let route = sync_settings_and_route_for_transfer(&app, &state, Some(generation)).await;
            if state.lock().generation != generation {
                return;
            }
            if route.is_blocked() {
                DownloadResult::Failed { retryable: false }
            } else {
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
    state.notify.notify_one();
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
    state.notify.notify_one();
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
        state.notify.notify_one();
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
        let _ = sync_settings_and_route_for_transfer(&app, &state, None).await;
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
                _ = state.notify.notified() => {},
            }
            // Observe `recheck_requested` without clearing it here; only
            // `Inner::begin_check` consumes it atomically while setting
            // `checking = true` so `wait_for_pending_check` never sees a gap.
            let recheck = state.lock().recheck_requested;
            if recheck || Instant::now() >= next_check {
                run_check(&app, &state, false, true).await;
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
            run_check(window.app_handle(), &updater, true, false).await;
            wait_for_pending_check(&updater, || {
                crate::compose::is_quitting(window.app_handle())
            })
            .await;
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
                run_check(window.app_handle(), &updater, true, false).await;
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
