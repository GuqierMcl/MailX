//! Per-account serial offline download queue built on the shared body-flight
//! pipeline. Pending work is derived from message state on every scan, so
//! crashes, offline periods, and restarts resume without a task table.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use uuid::Uuid;

use super::*;
use crate::{
    mail::{
        Folder, FolderOfflinePhase, FolderOfflineStatus, OfflineDownload, OfflinePauseReason,
        OfflineStorageSummary,
    },
    storage::offline::{OfflineFolderMetrics, OfflineFolderSpec},
};

#[cfg(not(test))]
const OFFLINE_CONNECT_MAX_BACKOFF_SECS: u64 = 300;
#[cfg(not(test))]
const OFFLINE_CONNECT_BASE_BACKOFF_MS: u64 = 2_000;
#[cfg(not(test))]
const OFFLINE_AUTH_BASE_BACKOFF_MS: u64 = 60_000;
#[cfg(test)]
const OFFLINE_TEST_BASE_BACKOFF_MS: u64 = 5;
#[cfg(test)]
const OFFLINE_TEST_MAX_BACKOFF_MS: u64 = 20;

enum OfflineDownloadOutcome {
    Ready,
    Permanent,
    Transient(BodyFailureCode),
    Preempted,
    Skipped,
}

struct OfflineWorkerGuard {
    shared: Arc<Shared>,
    account_id: String,
    run_id: Uuid,
}

impl Drop for OfflineWorkerGuard {
    fn drop(&mut self) {
        if let Ok(mut flights) = self.shared.flights.lock()
            && flights
                .offline_workers
                .get(&self.account_id)
                .is_some_and(|worker| worker.run_id == self.run_id)
        {
            flights.offline_workers.remove(&self.account_id);
        }
    }
}

fn pause_reason_for(code: BodyFailureCode) -> OfflinePauseReason {
    match code {
        BodyFailureCode::Network => OfflinePauseReason::Network,
        BodyFailureCode::Authentication => OfflinePauseReason::Authentication,
        BodyFailureCode::ProviderPolicy => OfflinePauseReason::ProviderPolicy,
        BodyFailureCode::Protocol => OfflinePauseReason::Protocol,
        BodyFailureCode::Storage => OfflinePauseReason::Storage,
        BodyFailureCode::TooLarge | BodyFailureCode::Corrupt | BodyFailureCode::Stale => {
            OfflinePauseReason::Protocol
        }
    }
}

fn offline_backoff(failures: u32, reason: OfflinePauseReason) -> Duration {
    #[cfg(test)]
    {
        let _ = reason;
        let step = u64::from(failures.min(3));
        Duration::from_millis(
            (OFFLINE_TEST_BASE_BACKOFF_MS.saturating_mul(1u64 << step))
                .min(OFFLINE_TEST_MAX_BACKOFF_MS),
        )
    }
    #[cfg(not(test))]
    {
        let exponent = failures.min(9);
        let base = if matches!(
            reason,
            OfflinePauseReason::Authentication | OfflinePauseReason::ProviderPolicy
        ) {
            OFFLINE_AUTH_BASE_BACKOFF_MS
        } else {
            OFFLINE_CONNECT_BASE_BACKOFF_MS
        };
        let delay = base
            .saturating_mul(1u64 << exponent)
            .min(OFFLINE_CONNECT_MAX_BACKOFF_SECS * 1000);
        Duration::from_millis(delay)
    }
}

async fn wait_offline_wake(wake: &tokio::sync::Notify, delay: Duration) {
    if delay.is_zero() {
        return;
    }
    tokio::select! {
        () = wake.notified() => {}
        () = tokio::time::sleep(delay) => {}
    }
}

fn build_folder_status(
    spec: &OfflineFolderSpec,
    metrics: OfflineFolderMetrics,
    one_shot: bool,
    account_pause: Option<OfflinePauseReason>,
) -> FolderOfflineStatus {
    let pending = metrics
        .total
        .saturating_sub(metrics.done)
        .saturating_sub(metrics.failed);
    let window_only = spec.is_window_only() && !spec.keep_offline && !one_shot;
    let queued = spec.keep_offline || one_shot || (window_only && pending > 0 && !spec.sync_paused);
    let (phase, pause_reason) = if pending == 0 {
        let phase = if !window_only && (queued || metrics.done > 0 || metrics.failed > 0) {
            FolderOfflinePhase::Complete
        } else {
            FolderOfflinePhase::Idle
        };
        (phase, None)
    } else if !queued {
        (FolderOfflinePhase::Idle, None)
    } else if spec.sync_paused {
        (
            FolderOfflinePhase::Paused,
            Some(OfflinePauseReason::SyncPaused),
        )
    } else if let Some(reason) = account_pause {
        (FolderOfflinePhase::Paused, Some(reason))
    } else {
        (FolderOfflinePhase::Downloading, None)
    };
    FolderOfflineStatus {
        folder_id: spec.folder_id.clone(),
        account_id: spec.account_id.clone(),
        keep_offline: spec.keep_offline,
        window_only,
        phase,
        pause_reason,
        done: metrics.done,
        total: metrics.total,
        failed: metrics.failed,
        bytes: metrics.bytes,
        estimated_bytes: metrics.estimated_bytes,
        failure_reasons: metrics.failure_reasons,
    }
}

#[derive(Default)]
struct OfflineRuntimeSnapshot {
    pauses: HashMap<String, Option<OfflinePauseReason>>,
    one_shot: HashMap<String, HashSet<String>>,
    window: OfflineWindow,
}

impl BodyManager {
    /// Wakes the account's offline queue (or starts it) after a preference
    /// change, a folder change, or newly synced headers. Cheap when no folder
    /// is marked offline: the worker checks the database and exits.
    fn install_offline_wake_hook(self: &Arc<Self>) {
        if let Ok(mut hook) = self.shared.offline_wake.lock()
            && hook.is_none()
        {
            let weak = Arc::downgrade(self);
            *hook = Some(Arc::new(move |account: &str| {
                if let Some(manager) = weak.upgrade() {
                    manager.wake_offline(account);
                }
            }));
        }
    }

    pub(crate) fn notify_offline(self: &Arc<Self>, account_id: &str) {
        self.install_offline_wake_hook();
        let existing = self.shared.flights.lock().ok().and_then(|flights| {
            flights.offline_workers.get(account_id).map(|w| {
                w.dirty.store(true, Ordering::SeqCst);
                w.wake.clone()
            })
        });
        if let Some(wake) = existing {
            wake.notify_one();
            return;
        }
        self.start_offline_worker(account_id.to_owned());
    }

    /// Wakes the offline queue after new headers arrived. Starts a worker
    /// only when the account actually has an offline folder or one-shot
    /// download, so accounts without offline folders pay no cost per sync.
    pub(crate) fn wake_offline(self: &Arc<Self>, account_id: &str) {
        let has_memory_work = match self.shared.flights.lock() {
            Ok(flights) => {
                if let Some(worker) = flights.offline_workers.get(account_id) {
                    worker.dirty.store(true, Ordering::SeqCst);
                    worker.wake.notify_one();
                    return;
                }
                flights.offline_window.is_enabled()
                    || flights
                        .offline_one_shot
                        .get(account_id)
                        .is_some_and(|ids| !ids.is_empty())
            }
            Err(_) => return,
        };
        if has_memory_work {
            self.start_offline_worker(account_id.to_owned());
            return;
        }
        let Some(service) = self.shared.service.upgrade() else {
            return;
        };
        let manager = self.clone();
        let account = account_id.to_owned();
        self.runtime.spawn(async move {
            let check_account = account.clone();
            let has_keep = manager
                .runtime
                .spawn_blocking(move || {
                    let service = crate::accounts::lock_service(&service);
                    service
                        .offline_keep_folders(Some(&check_account))
                        .map(|folders| !folders.is_empty())
                        .unwrap_or(false)
                })
                .await
                .unwrap_or(false);
            if has_keep {
                manager.notify_offline(&account);
            }
        });
    }

    /// Queues a one-shot offline download for the folder's currently known
    /// messages without changing `keep_offline`.
    pub(crate) fn request_offline_download(self: &Arc<Self>, account_id: &str, folder_id: &str) {
        if let Ok(mut flights) = self.shared.flights.lock() {
            flights
                .offline_one_shot
                .entry(account_id.to_owned())
                .or_default()
                .insert(folder_id.to_owned());
            let cleared = flights
                .offline_one_shot_failures
                .get_mut(account_id)
                .is_some_and(|set| {
                    set.remove(folder_id);
                    set.is_empty()
                });
            if cleared {
                flights.offline_one_shot_failures.remove(account_id);
            }
        }
        self.notify_offline(account_id);
        self.emit_offline_status_async(account_id.to_owned());
    }

    fn start_offline_worker(self: &Arc<Self>, account_id: String) {
        let Ok(mut flights) = self.shared.flights.lock() else {
            return;
        };
        if let Some(existing) = flights.offline_workers.get(&account_id) {
            existing.dirty.store(true, Ordering::SeqCst);
            existing.wake.notify_one();
            return;
        }
        let run_id = Uuid::new_v4();
        let wake = Arc::new(tokio::sync::Notify::new());
        let dirty = Arc::new(AtomicBool::new(false));
        let manager = self.clone();
        let account = account_id.clone();
        let wake_task = wake.clone();
        let dirty_task = dirty.clone();
        let job = self.runtime.spawn(async move {
            manager
                .offline_account_loop(account, wake_task, dirty_task, run_id)
                .await;
        });
        flights.offline_workers.insert(
            account_id,
            OfflineWorker {
                run_id,
                wake,
                dirty,
                abort: job.abort_handle(),
                pause_reason: None,
            },
        );
    }

    fn set_offline_pause_state(
        &self,
        account_id: &str,
        run_id: Uuid,
        reason: Option<OfflinePauseReason>,
    ) -> bool {
        if let Ok(mut flights) = self.shared.flights.lock()
            && let Some(worker) = flights.offline_workers.get_mut(account_id)
            && worker.run_id == run_id
        {
            worker.pause_reason = reason;
            return true;
        }
        false
    }

    /// Returns true when the worker was woken while trying to exit, in which
    /// case it keeps running; otherwise removes the worker entry atomically
    /// under the same lock `notify_offline` uses, so a wake cannot be lost.
    fn offline_worker_wake_pending(
        &self,
        account_id: &str,
        run_id: Uuid,
        dirty: &AtomicBool,
    ) -> bool {
        let Ok(mut flights) = self.shared.flights.lock() else {
            return false;
        };
        let is_self = flights
            .offline_workers
            .get(account_id)
            .is_some_and(|worker| worker.run_id == run_id);
        if !is_self {
            return false;
        }
        if dirty.swap(false, Ordering::SeqCst) {
            return true;
        }
        flights.offline_workers.remove(account_id);
        false
    }

    /// Moves a drained one-shot folder out of the work queue. If it left
    /// permanent failures behind, keep a display-only marker so the failure
    /// count and reasons stay visible without keeping the folder queued for
    /// future mail.
    fn finish_offline_one_shot(&self, account_id: &str, folder_id: &str, failed: bool) {
        let Ok(mut flights) = self.shared.flights.lock() else {
            return;
        };
        let mut was_one_shot = false;
        let mut remove_work = false;
        if let Some(set) = flights.offline_one_shot.get_mut(account_id) {
            was_one_shot = set.remove(folder_id);
            remove_work = set.is_empty();
        }
        if remove_work {
            flights.offline_one_shot.remove(account_id);
        }
        if was_one_shot && failed {
            flights
                .offline_one_shot_failures
                .entry(account_id.to_owned())
                .or_default()
                .insert(folder_id.to_owned());
        } else {
            let mut remove_failures = false;
            if let Some(set) = flights.offline_one_shot_failures.get_mut(account_id) {
                set.remove(folder_id);
                remove_failures = set.is_empty();
            }
            if remove_failures {
                flights.offline_one_shot_failures.remove(account_id);
            }
        }
    }

    fn offline_runtime_snapshot(&self, account_filter: Option<&str>) -> OfflineRuntimeSnapshot {
        let Ok(flights) = self.shared.flights.lock() else {
            return OfflineRuntimeSnapshot::default();
        };
        let pauses = flights
            .offline_workers
            .iter()
            .filter(|(account, _)| account_filter.is_none_or(|wanted| wanted == account.as_str()))
            .map(|(account, worker)| (account.clone(), worker.pause_reason))
            .collect();
        let mut one_shot: HashMap<String, HashSet<String>> = flights
            .offline_one_shot
            .iter()
            .filter(|(account, _)| account_filter.is_none_or(|wanted| wanted == account.as_str()))
            .map(|(account, set)| (account.clone(), set.clone()))
            .collect();
        for (account, set) in &flights.offline_one_shot_failures {
            if account_filter.is_some_and(|wanted| wanted != account.as_str()) {
                continue;
            }
            one_shot
                .entry(account.clone())
                .or_default()
                .extend(set.iter().cloned());
        }
        OfflineRuntimeSnapshot {
            pauses,
            one_shot,
            window: flights.offline_window,
        }
    }

    fn record_offline_cached_id(&self, account_id: &str, message_id: &str) {
        if let Ok(mut map) = self.shared.offline_cached_ids.lock() {
            let list = map.entry(account_id.to_owned()).or_default();
            if !list.iter().any(|existing| existing == message_id) {
                list.push(message_id.to_owned());
            }
        }
    }

    fn take_offline_cached_ids(&self, account_id: &str) -> Vec<String> {
        self.shared
            .offline_cached_ids
            .lock()
            .ok()
            .and_then(|mut map| map.remove(account_id))
            .unwrap_or_default()
    }

    async fn snapshot_offline_statuses(
        &self,
        account_filter: Option<&str>,
    ) -> Result<Vec<FolderOfflineStatus>, AppError> {
        let OfflineRuntimeSnapshot {
            pauses,
            one_shot,
            window,
        } = self.offline_runtime_snapshot(account_filter);
        let cutoff = window.cutoff_rfc3339(chrono::Utc::now());
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let filter = account_filter.map(str::to_owned);
        self.runtime
            .spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                let mut folders = service.offline_visible_folders(filter.as_deref())?;
                let mut seen: HashSet<String> =
                    folders.iter().map(|f| f.folder_id.clone()).collect();
                for (account, ids) in &one_shot {
                    if filter.as_deref().is_some_and(|wanted| wanted != account) {
                        continue;
                    }
                    for id in ids {
                        if seen.contains(id) {
                            continue;
                        }
                        if let Some(spec) = service.offline_folder_spec(id)?
                            && &spec.account_id == account
                        {
                            seen.insert(id.clone());
                            folders.push(spec);
                        }
                    }
                }
                let mut statuses = Vec::with_capacity(folders.len());
                for spec in folders {
                    let metrics = service.offline_folder_metrics_scoped(&spec)?;
                    let one = one_shot
                        .get(&spec.account_id)
                        .is_some_and(|ids| ids.contains(&spec.folder_id));
                    let pause = pauses.get(&spec.account_id).copied().flatten();
                    statuses.push(build_folder_status(&spec, metrics, one, pause));
                }
                if let Some(cutoff_after) = cutoff {
                    let active_window = service.offline_window_active_metrics(
                        filter.as_deref(),
                        cutoff_after.as_deref(),
                    )?;
                    for (spec, metrics) in active_window {
                        if seen.contains(&spec.folder_id) {
                            continue;
                        }
                        let pause = pauses.get(&spec.account_id).copied().flatten();
                        statuses.push(build_folder_status(&spec, metrics, false, pause));
                    }
                }
                Ok::<_, AppError>(statuses)
            })
            .await
            .map_err(|_| internal())?
    }

    pub(crate) async fn offline_statuses(&self) -> Result<Vec<FolderOfflineStatus>, AppError> {
        self.snapshot_offline_statuses(None).await
    }

    async fn emit_offline_status_now(&self, account_id: &str) {
        let Ok(statuses) = self.snapshot_offline_statuses(Some(account_id)).await else {
            return;
        };
        if let Some(events) = &self.shared.events {
            let cached_email_ids = self.take_offline_cached_ids(account_id);
            events.emit(&CoreEvent::OfflineDownload(OfflineDownload {
                account_id: account_id.to_owned(),
                folders: statuses,
                cached_email_ids,
            }));
        }
    }

    pub(super) fn emit_offline_status_async(self: &Arc<Self>, account_id: String) {
        let manager = self.clone();
        self.runtime.spawn(async move {
            manager.emit_offline_status_now(&account_id).await;
        });
    }

    async fn maybe_emit_offline_status(
        self: &Arc<Self>,
        account_id: &str,
        last_emit: &mut Option<Instant>,
    ) {
        if last_emit.is_some_and(|last| last.elapsed() < OFFLINE_EMIT_INTERVAL) {
            return;
        }
        *last_emit = Some(Instant::now());
        self.emit_offline_status_now(account_id).await;
    }

    async fn offline_work_folders(
        self: &Arc<Self>,
        account_id: &str,
    ) -> Result<Vec<OfflineFolderSpec>, AppError> {
        let (one_shot, window) = self
            .shared
            .flights
            .lock()
            .ok()
            .map(|flights| {
                (
                    flights
                        .offline_one_shot
                        .get(account_id)
                        .cloned()
                        .unwrap_or_default(),
                    flights.offline_window,
                )
            })
            .unwrap_or_default();
        let cutoff = window.cutoff_rfc3339(chrono::Utc::now());
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let account = account_id.to_owned();
        let snapshot = one_shot.clone();
        let (mut folders, valid) = self
            .runtime
            .spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                let mut folders = service.offline_keep_folders(Some(&account))?;
                let mut seen: HashSet<String> =
                    folders.iter().map(|f| f.folder_id.clone()).collect();
                let mut valid = HashSet::new();
                for id in &snapshot {
                    if seen.contains(id) {
                        valid.insert(id.clone());
                        continue;
                    }
                    if let Some(spec) = service.offline_folder_spec(id)?
                        && spec.account_id == account
                    {
                        seen.insert(id.clone());
                        valid.insert(id.clone());
                        folders.push(spec);
                    }
                }
                if let Some(cutoff_after) = cutoff {
                    for spec in
                        service.offline_window_folders(Some(&account), cutoff_after.as_deref())?
                    {
                        if seen.insert(spec.folder_id.clone()) {
                            folders.push(spec);
                        }
                    }
                }
                Ok::<_, AppError>((folders, valid))
            })
            .await
            .map_err(|_| internal())??;
        folders.sort_by_key(|spec| {
            (
                spec.role != FolderRole::Inbox,
                spec.is_window_only(),
                spec.role != FolderRole::Sent,
            )
        });
        if let Ok(mut flights) = self.shared.flights.lock()
            && let Some(set) = flights.offline_one_shot.get_mut(account_id)
        {
            // Remove only the snapshot ids that failed validation; requests
            // inserted while the database query ran stay queued.
            for id in &one_shot {
                if !valid.contains(id) {
                    set.remove(id);
                }
            }
            if set.is_empty() {
                flights.offline_one_shot.remove(account_id);
            }
        }
        Ok(folders)
    }

    async fn offline_folder_queued(
        &self,
        account_id: &str,
        spec: &OfflineFolderSpec,
    ) -> Result<bool, AppError> {
        let (one_shot, window_on) = self
            .shared
            .flights
            .lock()
            .ok()
            .map(|flights| {
                (
                    flights
                        .offline_one_shot
                        .get(account_id)
                        .is_some_and(|ids| ids.contains(&spec.folder_id)),
                    flights.offline_window.is_enabled(),
                )
            })
            .unwrap_or((false, false));
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let folder = spec.folder_id.clone();
        let account = account_id.to_owned();
        let pin = spec.pin();
        self.runtime
            .spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                let Some(db_spec) = service.offline_folder_spec(&folder)? else {
                    return Ok(false);
                };
                Ok(db_spec.account_id == account
                    && !db_spec.sync_paused
                    && if pin {
                        db_spec.keep_offline || one_shot
                    } else {
                        window_on && db_spec.eligible_for_window
                    })
            })
            .await
            .map_err(|_| internal())?
    }

    async fn offline_folder_metrics(
        &self,
        spec: &OfflineFolderSpec,
    ) -> Result<OfflineFolderMetrics, AppError> {
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let spec = spec.clone();
        self.runtime
            .spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                service.offline_folder_metrics_scoped(&spec)
            })
            .await
            .map_err(|_| internal())?
    }

    async fn offline_candidates(&self, spec: &OfflineFolderSpec) -> Result<Vec<String>, AppError> {
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let spec = spec.clone();
        self.runtime
            .spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                service.offline_pending_candidates_scoped(&spec, OFFLINE_CANDIDATE_BATCH)
            })
            .await
            .map_err(|_| internal())?
    }

    async fn offline_verify_window_complete(&self, message_id: &str) -> Result<bool, AppError> {
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let id = message_id.to_owned();
        self.runtime
            .spawn_blocking(move || {
                let service = crate::accounts::lock_service(&service);
                service.offline_verify_window_complete(&id)
            })
            .await
            .map_err(|_| internal())?
    }

    async fn offline_pin_full(
        &self,
        account_id: &str,
        folder_id: &str,
        message_id: &str,
    ) -> Result<bool, AppError> {
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let shared = self.shared.clone();
        let account = account_id.to_owned();
        let folder = folder_id.to_owned();
        let id = message_id.to_owned();
        self.runtime
            .spawn_blocking(move || {
                let mut service = crate::accounts::lock_service(&service);
                let flights = shared.flights.lock().map_err(|_| internal())?;
                let one_shot = flights
                    .offline_one_shot
                    .get(&account)
                    .is_some_and(|ids| ids.contains(&folder));
                let queued = service.offline_folder_spec(&folder)?.is_some_and(|spec| {
                    spec.account_id == account && (spec.keep_offline || one_shot)
                });
                if !queued {
                    return Ok(false);
                }
                service.offline_mark_pinned(&id)
            })
            .await
            .map_err(|_| internal())?
    }

    fn offline_error_outcome(error: AppError) -> OfflineDownloadOutcome {
        match error.code {
            ErrorCode::Conflict => OfflineDownloadOutcome::Preempted,
            ErrorCode::NotFound | ErrorCode::BodyFetchFailed | ErrorCode::BodyNotCached => {
                OfflineDownloadOutcome::Skipped
            }
            ErrorCode::StorageUnavailable
            | ErrorCode::StorageIncompatible
            | ErrorCode::Internal => OfflineDownloadOutcome::Transient(BodyFailureCode::Storage),
            _ => OfflineDownloadOutcome::Transient(BodyFailureCode::Protocol),
        }
    }

    async fn offline_download_one(
        &self,
        account_id: &str,
        spec: &OfflineFolderSpec,
        message_id: &str,
    ) -> OfflineDownloadOutcome {
        let pin = spec.pin();
        let result = self
            .register(
                message_id.to_owned(),
                ReadMode::Offline { pin },
                Instant::now(),
            )
            .await;
        let outcome = match result {
            Ok(Some((waiter, _))) => wait_for_body(waiter).await,
            Ok(None) => return OfflineDownloadOutcome::Skipped,
            Err(error) => return Self::offline_error_outcome(error),
        };
        match outcome {
            FlightOutcome::Ready => {
                if pin {
                    match self
                        .offline_pin_full(account_id, &spec.folder_id, message_id)
                        .await
                    {
                        Ok(true) => {
                            self.record_offline_cached_id(account_id, message_id);
                            OfflineDownloadOutcome::Ready
                        }
                        // Joined a flight that only stored a partial body (for
                        // example a concurrent foreground read): rescan so a full
                        // upgrade is requested instead of counting it as done.
                        Ok(false) => OfflineDownloadOutcome::Preempted,
                        Err(error) => Self::offline_error_outcome(error),
                    }
                } else {
                    match self.offline_verify_window_complete(message_id).await {
                        Ok(true) => {
                            self.record_offline_cached_id(account_id, message_id);
                            OfflineDownloadOutcome::Ready
                        }
                        Ok(false) => OfflineDownloadOutcome::Preempted,
                        Err(error) => Self::offline_error_outcome(error),
                    }
                }
            }
            FlightOutcome::RecordedFailure(code) | FlightOutcome::PreservedFailure(code) => {
                if code.is_retryable() {
                    OfflineDownloadOutcome::Transient(code)
                } else {
                    OfflineDownloadOutcome::Permanent
                }
            }
            FlightOutcome::PrefetchSkipped | FlightOutcome::PrefetchAborted => {
                OfflineDownloadOutcome::Skipped
            }
            FlightOutcome::Err(error) => Self::offline_error_outcome(error),
        }
    }

    async fn offline_account_loop(
        self: Arc<Self>,
        account_id: String,
        wake: Arc<tokio::sync::Notify>,
        dirty: Arc<AtomicBool>,
        run_id: Uuid,
    ) {
        let _guard = OfflineWorkerGuard {
            shared: self.shared.clone(),
            account_id: account_id.clone(),
            run_id,
        };
        let mut failures = 0u32;
        let mut last_emit: Option<Instant> = None;
        let mut skipped_in_pass: HashSet<String> = HashSet::new();
        'outer: loop {
            if dirty.swap(false, Ordering::SeqCst) {
                skipped_in_pass.clear();
            }
            let folders = match self.offline_work_folders(&account_id).await {
                Ok(folders) => folders,
                Err(_) => {
                    self.emit_offline_status_now(&account_id).await;
                    last_emit = None;
                    wait_offline_wake(&wake, OFFLINE_IDLE_RESCAN).await;
                    continue;
                }
            };
            if folders.is_empty() {
                if self.offline_worker_wake_pending(&account_id, run_id, &dirty) {
                    continue;
                }
                self.emit_offline_status_now(&account_id).await;
                return;
            }
            let mut made_progress = false;
            for folder in folders {
                if folder.sync_paused {
                    continue;
                }
                let mut attempts_in_folder = 0u32;
                'folder: loop {
                    match self.offline_folder_queued(&account_id, &folder).await {
                        Ok(true) => {}
                        _ => break 'folder,
                    }
                    let candidates: Vec<String> = match self.offline_candidates(&folder).await {
                        Ok(ids) => ids
                            .into_iter()
                            .filter(|id| !skipped_in_pass.contains(id))
                            .collect(),
                        Err(_) => break 'folder,
                    };
                    if candidates.is_empty() {
                        if folder.pin()
                            && let Ok(metrics) = self.offline_folder_metrics(&folder).await
                        {
                            self.finish_offline_one_shot(
                                &account_id,
                                &folder.folder_id,
                                metrics.failed > 0,
                            );
                        }
                        break 'folder;
                    }
                    for message_id in candidates {
                        match self.offline_folder_queued(&account_id, &folder).await {
                            Ok(true) => {}
                            _ => break 'folder,
                        }
                        if attempts_in_folder > 0 && !OFFLINE_PACE.is_zero() {
                            tokio::time::sleep(OFFLINE_PACE).await;
                        }
                        attempts_in_folder = attempts_in_folder.saturating_add(1);
                        let outcome = self
                            .offline_download_one(&account_id, &folder, &message_id)
                            .await;
                        match outcome {
                            OfflineDownloadOutcome::Ready | OfflineDownloadOutcome::Permanent => {
                                made_progress = true;
                                failures = 0;
                                self.set_offline_pause_state(&account_id, run_id, None);
                                self.maybe_emit_offline_status(&account_id, &mut last_emit)
                                    .await;
                            }
                            OfflineDownloadOutcome::Transient(code) => {
                                let reason = pause_reason_for(code);
                                let delay = offline_backoff(failures, reason);
                                failures = failures.saturating_add(1);
                                self.set_offline_pause_state(&account_id, run_id, Some(reason));
                                self.emit_offline_status_now(&account_id).await;
                                wait_offline_wake(&wake, delay).await;
                                self.set_offline_pause_state(&account_id, run_id, None);
                                last_emit = None;
                                continue 'outer;
                            }
                            OfflineDownloadOutcome::Preempted => {
                                #[cfg(test)]
                                let delay = Duration::from_millis(2);
                                #[cfg(not(test))]
                                let delay = Duration::from_millis(150);
                                wait_offline_wake(&wake, delay).await;
                                continue 'outer;
                            }
                            OfflineDownloadOutcome::Skipped => {
                                skipped_in_pass.insert(message_id);
                                continue;
                            }
                        }
                    }
                    // More candidates may be waiting beyond this batch.
                    if attempts_in_folder == 0 {
                        break 'folder;
                    }
                }
            }
            self.emit_offline_status_now(&account_id).await;
            last_emit = Some(Instant::now());
            let remaining = match self.offline_work_folders(&account_id).await {
                Ok(folders) => folders,
                Err(_) => {
                    wait_offline_wake(&wake, OFFLINE_IDLE_RESCAN).await;
                    continue;
                }
            };
            let mut idle = true;
            for folder in &remaining {
                if folder.sync_paused {
                    continue;
                }
                match self.offline_candidates(folder).await {
                    Ok(ids) => {
                        if ids.iter().any(|id| !skipped_in_pass.contains(id)) {
                            idle = false;
                            break;
                        }
                    }
                    Err(_) => {
                        idle = false;
                        break;
                    }
                }
            }
            if idle {
                if self.offline_worker_wake_pending(&account_id, run_id, &dirty) {
                    continue 'outer;
                }
                self.emit_offline_status_now(&account_id).await;
                return;
            }
            if !made_progress {
                wait_offline_wake(&wake, OFFLINE_IDLE_RESCAN).await;
            }
        }
    }

    /// Clears one folder's offline cache, cancelling any in-flight offline
    /// flight for that folder first so a late commit cannot re-pin a body.
    pub(crate) async fn clear_folder_offline_cache(
        self: &Arc<Self>,
        folder_id: &str,
    ) -> Result<Folder, AppError> {
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let shared = self.shared.clone();
        let folder = folder_id.to_owned();
        let folder = self
            .runtime
            .spawn_blocking(move || {
                let mut service = crate::accounts::lock_service(&service);
                let mut flights = shared.flights.lock().map_err(|_| internal())?;
                let ids: Vec<String> = flights
                    .messages
                    .iter()
                    .filter(|(_, flight)| {
                        flight.token.offline && flight.token.identity.folder_id == folder
                    })
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in ids {
                    if let Some(flight) = flights.messages.get_mut(&id)
                        && !flight.interruptible
                    {
                        // A foreground reader joined this offline flight: let
                        // it finish for the reader, but never pin its result.
                        flight.token.offline_pin.store(false, Ordering::SeqCst);
                        continue;
                    }
                    if let Some(flight) = flights.messages.remove(&id) {
                        flight.abort.abort();
                        flight
                            .result
                            .send_replace(Some(FlightOutcome::Err(AppError::new(
                                ErrorCode::Conflict,
                            ))));
                        service.body_reset(&flight.token.identity)?;
                    }
                }
                for set in flights.offline_one_shot.values_mut() {
                    set.remove(&folder);
                }
                flights.offline_one_shot.retain(|_, set| !set.is_empty());
                for set in flights.offline_one_shot_failures.values_mut() {
                    set.remove(&folder);
                }
                flights
                    .offline_one_shot_failures
                    .retain(|_, set| !set.is_empty());
                service.offline_clear_folder(&folder)
            })
            .await
            .map_err(|_| internal())??;
        self.notify_offline(&folder.account_id);
        self.emit_offline_status_async(folder.account_id.clone());
        Ok(folder)
    }

    /// Clears every pinned offline body and disables `keep_offline` for all
    /// folders, cancelling active offline flights and workers first.
    pub(crate) async fn clear_all_offline_cache(
        self: &Arc<Self>,
    ) -> Result<OfflineStorageSummary, AppError> {
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let shared = self.shared.clone();
        let (summary, accounts) = self
            .runtime
            .spawn_blocking(move || {
                let mut service = crate::accounts::lock_service(&service);
                let mut flights = shared.flights.lock().map_err(|_| internal())?;
                let mut accounts: HashSet<String> = service
                    .list()?
                    .into_iter()
                    .map(|account| account.id)
                    .collect();
                accounts.extend(service.offline_accounts_with_pinned()?);
                accounts.extend(service.offline_accounts_with_keep_folders()?);
                accounts.extend(flights.offline_workers.keys().cloned());
                accounts.extend(flights.offline_one_shot.keys().cloned());
                accounts.extend(flights.offline_one_shot_failures.keys().cloned());
                let ids: Vec<String> = flights
                    .messages
                    .iter()
                    .filter(|(_, flight)| flight.token.offline)
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in ids {
                    if let Some(flight) = flights.messages.get_mut(&id)
                        && !flight.interruptible
                    {
                        // Shared with a foreground reader: keep the transfer,
                        // but clear its offline pinning intent.
                        flight.token.offline_pin.store(false, Ordering::SeqCst);
                        continue;
                    }
                    if let Some(flight) = flights.messages.remove(&id) {
                        flight.abort.abort();
                        flight
                            .result
                            .send_replace(Some(FlightOutcome::Err(AppError::new(
                                ErrorCode::Conflict,
                            ))));
                        service.body_reset(&flight.token.identity)?;
                    }
                }
                for (_, worker) in flights.offline_workers.drain() {
                    worker.abort.abort();
                }
                flights.offline_one_shot.clear();
                flights.offline_one_shot_failures.clear();
                service.offline_clear_all()?;
                let summary = service.offline_storage_summary()?;
                Ok::<_, AppError>((summary, accounts))
            })
            .await
            .map_err(|_| internal())??;
        for account in accounts {
            self.emit_offline_status_async(account);
        }
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::mail::{FolderOfflinePhase, FolderPreferencePatch, OfflineFailureCount};
    use crate::sync::bodies::tests::{Fixture, RAW, connection, fixture, session, wait_until};
    use tokio::time::timeout;

    fn enable_keep_offline(fixture: &Fixture) {
        let mut service = fixture.service.lock().unwrap();
        let (folder, _, _) = service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: fixture.target.folder_id.clone(),
                keep_offline: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert!(folder.keep_offline);
    }

    async fn wait_status(
        fixture: &Fixture,
        folder_id: &str,
        condition: impl Fn(&FolderOfflineStatus) -> bool,
    ) -> FolderOfflineStatus {
        timeout(Duration::from_secs(4), async {
            loop {
                let statuses = fixture.manager.offline_statuses().await.unwrap();
                if let Some(status) = statuses.iter().find(|s| s.folder_id == folder_id)
                    && condition(status)
                {
                    return status.clone();
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("offline status did not reach the expected state")
    }

    fn message_flags(fixture: &tests::Fixture, index: usize) -> (String, String, bool, bool) {
        let service = fixture.service.lock().unwrap();
        service
            .storage()
            .db
            .query_row(
                "SELECT m.body_state, m.body_retention, m.is_read,
                        COALESCE((SELECT b.is_partial FROM message_bodies b WHERE b.message_id = m.id), 0)
                 FROM messages m WHERE m.id = ?1",
                [&fixture.messages[index]],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap()
    }

    #[tokio::test]
    async fn keep_offline_downloads_full_body_pins_it_and_preserves_read_state() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);

        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(1, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());
        release.send(()).unwrap();
        server.await.unwrap();

        let status = wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete && status.done == 1
        })
        .await;
        assert_eq!(status.total, 1);
        assert_eq!(status.failed, 0);
        assert_eq!(status.bytes, RAW.len() as u64);
        assert!(status.keep_offline);

        let (body_state, retention, is_read, is_partial) = message_flags(&fixture, 0);
        assert_eq!(body_state, "ready");
        assert_eq!(retention, "pinned");
        assert!(!is_read, "offline download must not mark the message read");
        assert!(!is_partial);
        let detail = fixture
            .service
            .lock()
            .unwrap()
            .get_email(&fixture.messages[0])
            .unwrap();
        assert_eq!(
            detail.summary.offline_state,
            crate::mail::OfflineState::OfflineReady
        );
        assert!(!detail.summary.is_read);
    }

    #[tokio::test]
    async fn keep_offline_upgrades_a_partial_body_to_full_and_pins_it() {
        const PARTIAL: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <body@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"upgrade\"\r\n\r\n--upgrade\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\nsynthetic body\r\n--upgrade\r\nContent-Type: application/octet-stream; name=\"note.bin\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"note.bin\"\r\nX-MailX-Deferred-Attachment: 4\r\n\r\n\r\n--upgrade--\r\n";
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        {
            let mut service = fixture.service.lock().unwrap();
            let identity = service.body_identity(&fixture.messages[0]).unwrap();
            let blob = service.body_blobs().put(PARTIAL).unwrap();
            let rendered =
                crate::mail::render::render_stored(PARTIAL, &identity.message_id, true).unwrap();
            assert!(service.body_begin(&identity).unwrap());
            assert!(
                service
                    .body_commit_download(&identity, &blob, &rendered, true, false)
                    .unwrap()
            );
        }
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);

        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(1, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());
        release.send(()).unwrap();
        server.await.unwrap();

        let status = wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete && status.done == 1
        })
        .await;
        assert_eq!(status.failed, 0);
        let (body_state, retention, is_read, is_partial) = message_flags(&fixture, 0);
        assert_eq!(body_state, "ready");
        assert_eq!(retention, "pinned");
        assert!(!is_partial, "partial cache must be upgraded to full MIME");
        assert!(!is_read);
    }

    #[tokio::test]
    async fn permanent_failure_is_skipped_with_a_reason_and_not_retried() {
        let oversize = u32::try_from(crate::mail::render::MAX_MESSAGE_BYTES + 1).unwrap();
        let mut fixture = fixture(&[Some(oversize)]);
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);

        let status = wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete && status.failed == 1
        })
        .await;
        assert_eq!(status.done, 0);
        assert_eq!(
            status.failure_reasons,
            vec![OfflineFailureCount {
                code: BodyFailureCode::TooLarge,
                count: 1,
            }]
        );
        let (body_state, retention, is_read, _) = message_flags(&fixture, 0);
        // Skipping an unopened oversize IMAP message in background offline sync
        // records `offline_failure = 'tooLarge'` while keeping `body_state = 'missing'`
        // so foreground BODYSTRUCTURE partial reading remains available.
        assert_eq!(body_state, "missing");
        assert_eq!(retention, "cache");
        assert!(!is_read);
        // A known oversize message never opens a connection, and the queue
        // does not retry it in the background.
        assert!(
            tokio::time::timeout(Duration::from_millis(120), fixture.connections.recv())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn network_failure_pauses_the_account_queue_and_resumes_to_completion() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);
        let allow_success = AtomicBool::new(false);
        let mut paused_seen = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(Instant::now() < deadline, "offline queue never completed");
            if let Ok(Some(request)) =
                tokio::time::timeout(Duration::from_millis(15), fixture.connections.recv()).await
            {
                if allow_success.load(Ordering::SeqCst) {
                    let (body_session, release, server) = session(1, 7, RAW).await;
                    assert!(request.send(Ok(body_session)).is_ok());
                    release.send(()).unwrap();
                    tokio::spawn(server);
                } else {
                    let _ = request.send(Err(ImapError::Timeout));
                }
            }
            let statuses = fixture.manager.offline_statuses().await.unwrap();
            let Some(status) = statuses
                .iter()
                .find(|s| s.folder_id == fixture.target.folder_id)
            else {
                continue;
            };
            if status.phase == FolderOfflinePhase::Paused
                && status.pause_reason == Some(OfflinePauseReason::Network)
            {
                paused_seen = true;
                let (body_state, _, _, _) = message_flags(&fixture, 0);
                assert_eq!(body_state, "failed");
                allow_success.store(true, Ordering::SeqCst);
                fixture.manager.notify_offline(&fixture.account.id);
            }
            if paused_seen && status.phase == FolderOfflinePhase::Complete && status.done == 1 {
                break;
            }
        }
        assert!(paused_seen, "account queue must report the transient pause");
        let (body_state, retention, is_read, _) = message_flags(&fixture, 0);
        assert_eq!(body_state, "ready");
        assert_eq!(retention, "pinned");
        assert!(!is_read);
    }

    #[tokio::test]
    async fn foreground_fetch_shares_an_inflight_offline_download() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);
        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(1, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());

        let id = fixture.messages[0].clone();
        let manager = fixture.manager.clone();
        let foreground = tokio::spawn(async move { manager.fetch(id).await });
        // The foreground waiter joins the same flight instead of opening a second connection.
        assert!(
            tokio::time::timeout(Duration::from_millis(120), fixture.connections.recv())
                .await
                .is_err()
        );
        release.send(()).unwrap();
        server.await.unwrap();
        let detail = timeout(Duration::from_secs(3), foreground)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(detail.summary.body_state, BodyState::Ready);
        wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete && status.done == 1
        })
        .await;
        let (_, retention, _, _) = message_flags(&fixture, 0);
        assert_eq!(retention, "pinned");
    }

    #[tokio::test]
    async fn foreground_fetch_preempts_a_different_offline_download_and_the_queue_resumes() {
        let mut fixture = fixture(&[Some(RAW.len() as u32), Some(RAW.len() as u32)]);
        {
            let service = fixture.service.lock().unwrap();
            // Make message 0 the newest so the queue starts with it.
            service
                .storage()
                .db
                .execute(
                    "UPDATE messages SET received_at = CASE WHEN id = ?1 THEN '2026-10-20T00:00:00.000Z' ELSE '2026-10-19T00:00:00.000Z' END WHERE id IN (?1, ?2)",
                    [&fixture.messages[0], &fixture.messages[1]],
                )
                .unwrap();
        }
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);

        // Background flight starts for message 0 and blocks in transfer.
        let first = connection(&mut fixture).await;
        let (background_session, background_release, background_server) = session(1, 7, RAW).await;
        assert!(first.send(Ok(background_session)).is_ok());

        // Foreground opens message 1: it interrupts the background flight.
        let foreground_id = fixture.messages[1].clone();
        let manager = fixture.manager.clone();
        let foreground = tokio::spawn(async move { manager.fetch(foreground_id).await });
        let second = connection(&mut fixture).await;
        let (foreground_session, foreground_release, foreground_server) = session(2, 7, RAW).await;
        assert!(second.send(Ok(foreground_session)).is_ok());
        foreground_release.send(()).unwrap();
        foreground_server.await.unwrap();
        let detail = timeout(Duration::from_secs(3), foreground)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(detail.summary.body_state, BodyState::Ready);
        let _ = background_release.send(());
        let _ = background_server.await;

        // The offline queue retries message 0 after being preempted.
        let third = connection(&mut fixture).await;
        let (retry_session, retry_release, retry_server) = session(1, 7, RAW).await;
        assert!(third.send(Ok(retry_session)).is_ok());
        retry_release.send(()).unwrap();
        retry_server.await.unwrap();

        let status = wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete && status.done == 2
        })
        .await;
        assert_eq!(status.total, 2);
        assert_eq!(status.failed, 0);
        for index in 0..2 {
            let (body_state, retention, is_read, _) = message_flags(&fixture, index);
            assert_eq!(body_state, "ready");
            assert_eq!(retention, "pinned");
            assert!(!is_read);
        }
    }

    #[tokio::test]
    async fn cached_full_body_is_pinned_without_a_network_fetch() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        {
            let mut service = fixture.service.lock().unwrap();
            let identity = service.body_identity(&fixture.messages[0]).unwrap();
            let blob = service.body_blobs().put(RAW).unwrap();
            let rendered = crate::mail::render::render(RAW, &identity.message_id).unwrap();
            assert!(service.body_begin(&identity).unwrap());
            assert!(
                service
                    .body_commit_download(&identity, &blob, &rendered, false, false)
                    .unwrap()
            );
        }
        let (state, retention, _, _) = message_flags(&fixture, 0);
        assert_eq!((state.as_str(), retention.as_str()), ("ready", "cache"));
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);

        let status = wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete
                && status.done == 1
                && status.bytes == RAW.len() as u64
        })
        .await;
        assert_eq!(status.failed, 0);
        let (_, retention, _, _) = message_flags(&fixture, 0);
        assert_eq!(
            retention, "pinned",
            "a full body cached before keep_offline must be pinned without re-downloading"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(120), fixture.connections.recv())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn clearing_an_offline_cache_prevents_a_late_pin_from_a_shared_foreground_flight() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        let id = fixture.messages[0].clone();
        let manager = fixture.manager.clone();
        let foreground = tokio::spawn(async move { manager.fetch(id).await });
        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(1, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());

        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);
        // The offline queue joins the foreground flight instead of opening a
        // second connection.
        assert!(
            tokio::time::timeout(Duration::from_millis(120), fixture.connections.recv())
                .await
                .is_err()
        );

        // Clear while the shared foreground flight is still in progress: the
        // foreground flight is not cancelled, but the finished body must not
        // be pinned after the user cleared the folder's offline cache.
        let cleared = fixture
            .manager
            .clear_folder_offline_cache(&fixture.target.folder_id)
            .await
            .unwrap();
        assert!(!cleared.keep_offline);

        release.send(()).unwrap();
        server.await.unwrap();
        let detail = timeout(Duration::from_secs(3), foreground)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(detail.summary.body_state, BodyState::Ready);
        tokio::time::sleep(Duration::from_millis(60)).await;
        let (_, retention, _, _) = message_flags(&fixture, 0);
        assert_eq!(
            retention, "cache",
            "clearing offline cache must win over a late offline pin"
        );
        let folder = fixture
            .service
            .lock()
            .unwrap()
            .mail_folders(&fixture.account.id)
            .unwrap()
            .into_iter()
            .find(|folder| folder.id == fixture.target.folder_id)
            .unwrap();
        assert!(!folder.keep_offline);
    }

    #[tokio::test]
    async fn one_shot_permanent_failure_keeps_reason_visible_without_keep_offline() {
        let oversize = u32::try_from(crate::mail::render::MAX_MESSAGE_BYTES + 1).unwrap();
        let mut fixture = fixture(&[Some(oversize)]);
        fixture
            .manager
            .request_offline_download(&fixture.account.id, &fixture.target.folder_id);

        let status = wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete && status.failed == 1
        })
        .await;
        assert!(!status.keep_offline);
        assert_eq!(
            status.failure_reasons,
            vec![OfflineFailureCount {
                code: BodyFailureCode::TooLarge,
                count: 1,
            }]
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(120), fixture.connections.recv())
                .await
                .is_err()
        );

        // The one-shot run finished, but its failure count and reason remain
        // visible until a later run succeeds or the cache is cleared.
        tokio::time::sleep(Duration::from_millis(40)).await;
        let statuses = fixture.manager.offline_statuses().await.unwrap();
        let still = statuses
            .iter()
            .find(|status| status.folder_id == fixture.target.folder_id)
            .expect("one-shot failure status stays visible");
        assert_eq!(still.failed, 1);
        assert_eq!(still.failure_reasons.len(), 1);
        assert_eq!(still.failure_reasons[0].code, BodyFailureCode::TooLarge);
        assert!(!still.keep_offline);
        {
            let flights = fixture.manager.shared.flights.lock().unwrap();
            assert!(
                flights
                    .offline_one_shot
                    .get(&fixture.account.id)
                    .is_none_or(|set| set.is_empty()),
                "a finished one-shot folder must not stay in the work queue"
            );
            assert!(
                flights
                    .offline_one_shot_failures
                    .get(&fixture.account.id)
                    .is_some_and(|set| set.contains(&fixture.target.folder_id)),
                "the failure marker is display-only"
            );
        }
        // Later sync wakes must not silently download new mail for a one-shot folder.
        fixture.manager.wake_offline(&fixture.account.id);
        assert!(
            tokio::time::timeout(Duration::from_millis(120), fixture.connections.recv())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn disabling_inbox_prefetch_does_not_cancel_an_offline_download() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);
        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(1, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());

        fixture
            .manager
            .set_offline_window(OfflineWindow::Off, u64::MAX)
            .unwrap();
        release.send(()).unwrap();
        server.await.unwrap();

        let status = wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete && status.done == 1
        })
        .await;
        assert_eq!(status.failed, 0);
        let (body_state, retention, _, _) = message_flags(&fixture, 0);
        assert_eq!(body_state, "ready");
        assert_eq!(retention, "pinned");
    }

    #[tokio::test]
    async fn one_shot_download_fetches_without_enabling_keep_offline() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        fixture
            .manager
            .request_offline_download(&fixture.account.id, &fixture.target.folder_id);
        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(1, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());
        release.send(()).unwrap();
        server.await.unwrap();

        let status = wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete && status.done == 1
        })
        .await;
        assert!(!status.keep_offline);
        let (body_state, retention, is_read, _) = message_flags(&fixture, 0);
        assert_eq!(body_state, "ready");
        assert_eq!(retention, "pinned");
        assert!(!is_read);
        let folder = fixture
            .service
            .lock()
            .unwrap()
            .mail_folders(&fixture.account.id)
            .unwrap()
            .into_iter()
            .find(|folder| folder.id == fixture.target.folder_id)
            .unwrap();
        assert!(!folder.keep_offline);
    }

    #[tokio::test]
    async fn foreground_open_serves_partial_cache_while_an_offline_upgrade_runs() {
        const PARTIAL: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <body@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"upgrade\"\r\n\r\n--upgrade\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\nsynthetic body\r\n--upgrade\r\nContent-Type: application/octet-stream; name=\"note.bin\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"note.bin\"\r\nX-MailX-Deferred-Attachment: 4\r\n\r\n\r\n--upgrade--\r\n";
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        {
            let mut service = fixture.service.lock().unwrap();
            let identity = service.body_identity(&fixture.messages[0]).unwrap();
            let blob = service.body_blobs().put(PARTIAL).unwrap();
            let rendered =
                crate::mail::render::render_stored(PARTIAL, &identity.message_id, true).unwrap();
            assert!(service.body_begin(&identity).unwrap());
            assert!(
                service
                    .body_commit_download(&identity, &blob, &rendered, true, false)
                    .unwrap()
            );
        }
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);
        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(1, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());

        // The offline worker is downloading the full MIME body. Opening the
        // message must return the readable partial cache immediately.
        let id = fixture.messages[0].clone();
        let manager = fixture.manager.clone();
        let foreground = tokio::spawn(async move { manager.fetch(id).await });
        let detail = timeout(Duration::from_millis(500), foreground)
            .await
            .expect("foreground open waited for the offline upgrade")
            .unwrap()
            .unwrap();
        assert_eq!(detail.summary.body_state, BodyState::Ready);

        release.send(()).unwrap();
        server.await.unwrap();
        wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete && status.done == 1
        })
        .await;
        let (_, retention, _, is_partial) = message_flags(&fixture, 0);
        assert_eq!(retention, "pinned");
        assert!(!is_partial);
    }

    #[tokio::test]
    async fn offline_download_does_not_abort_a_window_flight_joined_by_a_foreground_reader() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        fixture
            .manager
            .set_offline_window(OfflineWindow::Days30, 1)
            .unwrap();
        let started = Instant::now();
        let window_flight = super::super::register(
            fixture.manager.shared.clone(),
            fixture.manager.runtime.clone(),
            &fixture.messages[0],
            ReadMode::Offline { pin: false },
            started,
        )
        .unwrap();
        assert!(window_flight.is_some());
        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(1, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());

        // A foreground reader joins the prefetch flight.
        let id = fixture.messages[0].clone();
        let manager = fixture.manager.clone();
        let foreground = tokio::spawn(async move { manager.fetch(id).await });
        timeout(Duration::from_secs(2), async {
            loop {
                let joined = fixture
                    .manager
                    .shared
                    .flights
                    .lock()
                    .unwrap()
                    .messages
                    .values()
                    .any(|flight| !flight.interruptible);
                if joined {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        // The offline queue must join instead of aborting the shared flight.
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);
        assert!(
            tokio::time::timeout(Duration::from_millis(120), fixture.connections.recv())
                .await
                .is_err()
        );

        release.send(()).unwrap();
        server.await.unwrap();
        let detail = timeout(Duration::from_secs(3), foreground)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(detail.summary.body_state, BodyState::Ready);
        wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete && status.done == 1
        })
        .await;
    }

    #[tokio::test]
    async fn clearing_cache_lets_a_joined_foreground_reader_finish_without_pinning() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);
        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(1, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());

        let id = fixture.messages[0].clone();
        let manager = fixture.manager.clone();
        let foreground = tokio::spawn(async move { manager.fetch(id).await });
        timeout(Duration::from_secs(2), async {
            loop {
                let joined = fixture
                    .manager
                    .shared
                    .flights
                    .lock()
                    .unwrap()
                    .messages
                    .values()
                    .any(|flight| !flight.interruptible);
                if joined {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        let cleared = fixture
            .manager
            .clear_folder_offline_cache(&fixture.target.folder_id)
            .await
            .unwrap();
        assert!(!cleared.keep_offline);

        release.send(()).unwrap();
        server.await.unwrap();
        let detail = timeout(Duration::from_secs(3), foreground)
            .await
            .expect("clearing offline cache must not cancel the joined reader")
            .unwrap()
            .unwrap();
        assert_eq!(detail.summary.body_state, BodyState::Ready);
        tokio::time::sleep(Duration::from_millis(40)).await;
        let (_, retention, _, _) = message_flags(&fixture, 0);
        assert_eq!(retention, "cache");
    }

    #[tokio::test]
    async fn queue_resumes_from_existing_ready_bodies_without_redownloading_them() {
        let mut fixture = fixture(&[Some(RAW.len() as u32), Some(RAW.len() as u32)]);
        {
            let mut service = fixture.service.lock().unwrap();
            let identity = service.body_identity(&fixture.messages[0]).unwrap();
            let blob = service.body_blobs().put(RAW).unwrap();
            let rendered = crate::mail::render::render(RAW, &identity.message_id).unwrap();
            assert!(service.body_begin(&identity).unwrap());
            assert!(
                service
                    .body_commit_download(&identity, &blob, &rendered, false, false)
                    .unwrap()
            );
        }
        enable_keep_offline(&fixture);
        fixture.manager.notify_offline(&fixture.account.id);

        // Only message 1 is still missing; message 0 must not be fetched again.
        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(2, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());
        release.send(()).unwrap();
        server.await.unwrap();

        let status = wait_status(&fixture, &fixture.target.folder_id, |status| {
            status.phase == FolderOfflinePhase::Complete && status.done == 2
        })
        .await;
        assert_eq!(status.total, 2);
        assert_eq!(status.failed, 0);
        // The pre-existing full body is counted as offline even though it was
        // not downloaded by the offline queue.
        let (state_one, _, _, is_partial_one) = message_flags(&fixture, 1);
        assert_eq!(state_one, "ready");
        assert!(!is_partial_one);
    }

    #[tokio::test]
    async fn offline_window_downloads_full_cache_skips_old_and_hides_window_only_when_complete() {
        let mut fixture = fixture(&[Some(RAW.len() as u32), Some(RAW.len() as u32)]);
        // Message 0 is recent; message 1 is older than 30 days.
        let recent = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let old = (chrono::Utc::now() - chrono::Duration::days(60))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        {
            let service = fixture.service.lock().unwrap();
            service
                .storage()
                .db
                .execute(
                    "UPDATE messages SET received_at = ?1 WHERE id = ?2",
                    rusqlite::params![recent, fixture.messages[0]],
                )
                .unwrap();
            service
                .storage()
                .db
                .execute(
                    "UPDATE messages SET received_at = ?1 WHERE id = ?2",
                    rusqlite::params![old, fixture.messages[1]],
                )
                .unwrap();
        }
        fixture
            .manager
            .set_offline_window(OfflineWindow::Days30, 1)
            .unwrap();
        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(1, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());
        release.send(()).unwrap();
        server.await.unwrap();

        wait_until(|| {
            let (state, _, _, _) = message_flags(&fixture, 0);
            state == "ready"
        })
        .await;
        let (state_zero, retention_zero, _, is_partial_zero) = message_flags(&fixture, 0);
        assert_eq!(state_zero, "ready");
        assert_eq!(retention_zero, "cache");
        assert!(!is_partial_zero);
        let (state_one, _, _, _) = message_flags(&fixture, 1);
        assert_eq!(state_one, "missing");

        // Completed window-only folder is omitted from offline_statuses.
        let statuses = fixture.manager.offline_statuses().await.unwrap();
        assert!(
            statuses
                .iter()
                .all(|s| s.folder_id != fixture.target.folder_id),
            "completed window-only folder must be omitted: {statuses:?}"
        );

        // Storage summary counts remote 'cache' bodies and clear_all clears them
        // without sweeping header-only missing rows.
        let summary = fixture
            .service
            .lock()
            .unwrap()
            .offline_storage_summary()
            .unwrap();
        assert_eq!(summary.total_messages, 1);
        assert!(summary.total_bytes > 0);
        let cleared = fixture.manager.clear_all_offline_cache().await.unwrap();
        assert_eq!(cleared.total_messages, 0);
        assert_eq!(cleared.total_bytes, 0);
        let (after_zero, _, _, _) = message_flags(&fixture, 0);
        let (after_one, _, _, _) = message_flags(&fixture, 1);
        assert_eq!(after_zero, "missing");
        assert_eq!(after_one, "missing");
    }

    #[tokio::test]
    async fn turning_offline_window_off_preserves_foreground_joined_flight() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        fixture
            .manager
            .set_offline_window(OfflineWindow::Days30, 1)
            .unwrap();
        let started = Instant::now();
        let window_flight = super::super::register(
            fixture.manager.shared.clone(),
            fixture.manager.runtime.clone(),
            &fixture.messages[0],
            ReadMode::Offline { pin: false },
            started,
        )
        .unwrap();
        assert!(window_flight.is_some());
        let request = connection(&mut fixture).await;
        let (body_session, release, server) = session(1, 7, RAW).await;
        assert!(request.send(Ok(body_session)).is_ok());

        let id = fixture.messages[0].clone();
        let manager = fixture.manager.clone();
        let foreground = tokio::spawn(async move { manager.fetch(id).await });
        timeout(Duration::from_secs(2), async {
            loop {
                let joined = fixture
                    .manager
                    .shared
                    .flights
                    .lock()
                    .unwrap()
                    .messages
                    .values()
                    .any(|flight| !flight.interruptible);
                if joined {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        // Turning the window off must NOT abort the joined foreground read.
        fixture
            .manager
            .set_offline_window(OfflineWindow::Off, 2)
            .unwrap();
        release.send(()).unwrap();
        server.await.unwrap();
        let detail = timeout(Duration::from_secs(3), foreground)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(detail.summary.body_state, BodyState::Ready);
    }

    #[tokio::test]
    async fn window_only_partial_upgrade_failure_does_not_leak_into_visible_offline_statuses() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        let recent = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        {
            let mut service = fixture.service.lock().unwrap();
            service
                .storage()
                .db
                .execute(
                    "UPDATE messages SET received_at = ?1 WHERE id = ?2",
                    rusqlite::params![recent, fixture.messages[0]],
                )
                .unwrap();
            let identity = service.body_identity(&fixture.messages[0]).unwrap();
            let blob = service.body_blobs().put(RAW).unwrap();
            let rendered = crate::mail::render::render(RAW, &identity.message_id).unwrap();
            assert!(service.body_begin(&identity).unwrap());
            assert!(
                service
                    .body_commit_download(&identity, &blob, &rendered, true, false)
                    .unwrap()
            );
        }

        fixture
            .manager
            .set_offline_window(OfflineWindow::Days30, 1)
            .unwrap();
        let request = connection(&mut fixture).await;
        assert!(request.send(Err(ImapError::TooLarge)).is_ok());

        wait_until(|| {
            let service = fixture.service.lock().unwrap();
            let failure: Option<String> = service
                .storage()
                .db
                .query_row(
                    "SELECT offline_failure FROM messages WHERE id = ?1",
                    [&fixture.messages[0]],
                    |row| row.get(0),
                )
                .unwrap();
            failure.is_some()
        })
        .await;

        let statuses = fixture.manager.offline_statuses().await.unwrap();
        assert!(
            statuses
                .iter()
                .all(|status| status.folder_id != fixture.target.folder_id),
            "window-only partial upgrade failure must not leak into sidebar statuses: {statuses:?}"
        );
    }
}
