//! Per-account serial offline download queue built on the shared body-flight
//! pipeline. Pending work is derived from message state on every scan, so
//! crashes, offline periods, and restarts resume without a task table.

mod window;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
pub(super) use window::WindowSlot;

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
    Quarantined(BodyFailureCode),
    Transient(BodyFailureCode, Option<u32>),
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
        BodyFailureCode::TooLarge
        | BodyFailureCode::Corrupt
        | BodyFailureCode::Parse
        | BodyFailureCode::Stale => OfflinePauseReason::Protocol,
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
        fetch_positions: metrics.fetch_positions,
        network_requests: metrics.network_requests,
        unknown_size_requests: metrics.unknown_size_requests,
        failure_reasons: metrics.failure_reasons,
    }
}

#[derive(Default)]
struct OfflineRuntimeSnapshot {
    pauses: HashMap<String, Option<OfflinePauseReason>>,
    one_shot: HashMap<String, HashSet<String>>,
    global_window: OfflineWindow,
    account_windows: HashMap<String, OfflineWindow>,
    quarantined: HashMap<String, HashMap<String, (String, BodyFailureCode)>>,
}

impl OfflineRuntimeSnapshot {
    fn effective_window(&self, account_id: &str) -> OfflineWindow {
        self.account_windows
            .get(account_id)
            .copied()
            .unwrap_or(self.global_window)
    }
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
        if let Some(wake) = &self.shared.managed_wake {
            wake.notify_one();
            return;
        }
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
        if let Some(wake) = &self.shared.managed_wake {
            wake.notify_one();
            return;
        }
        let has_memory_work = match self.shared.flights.lock() {
            Ok(flights) => {
                if let Some(worker) = flights.offline_workers.get(account_id) {
                    worker.dirty.store(true, Ordering::SeqCst);
                    worker.wake.notify_one();
                    return;
                }
                flights.effective_offline_window(account_id).is_enabled()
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
        let Some(source) = self.upgrade_read_source() else {
            return;
        };
        let manager = self.clone();
        let account = account_id.to_owned();
        self.runtime.spawn(async move {
            let check_account = account.clone();
            let has_keep = manager
                .spawn_read_with(source, move |service| {
                    Ok(service
                        .offline_keep_folders(Some(&check_account))
                        .map(|folders| !folders.is_empty())
                        .unwrap_or(false))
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
            if let Some(quarantined) = flights.offline_quarantined.get_mut(account_id) {
                quarantined.retain(|_, (folder, _)| folder != folder_id);
                if quarantined.is_empty() {
                    flights.offline_quarantined.remove(account_id);
                }
            }
        }
        self.notify_offline(account_id);
        self.emit_offline_status_async(account_id.to_owned());
    }

    /// Immediately wakes a paused or idle offline worker for `account_id`,
    /// resetting retry backoff and (when `clear_quarantined` is true) clearing
    /// session-quarantined message markers so the user gets a fresh retry pass.
    pub(crate) fn retry_offline(self: &Arc<Self>, account_id: &str, clear_quarantined: bool) {
        let (wake, cleared_quarantine) = match self.shared.flights.lock() {
            Ok(mut flights) => {
                let cleared =
                    clear_quarantined && flights.offline_quarantined.remove(account_id).is_some();
                let wake = flights.offline_workers.get_mut(account_id).map(|worker| {
                    worker.pause_reason = None;
                    worker.dirty.store(true, Ordering::SeqCst);
                    worker.manual_retry.store(true, Ordering::SeqCst);
                    worker.wake.clone()
                });
                (wake, cleared)
            }
            Err(_) => return,
        };
        if let Some(wake) = wake {
            wake.notify_one();
            self.emit_offline_status_async(account_id.to_owned());
            return;
        }
        if clear_quarantined {
            self.wake_offline(account_id);
            if cleared_quarantine {
                self.emit_offline_status_async(account_id.to_owned());
            }
        }
    }

    /// Wakes every offline worker currently paused on a network error after
    /// OS connectivity returns so it does not sit idle for the full backoff.
    pub(crate) fn retry_network_paused_offline(self: &Arc<Self>) {
        let workers: Vec<(String, Arc<tokio::sync::Notify>)> = match self.shared.flights.lock() {
            Ok(mut flights) => flights
                .offline_workers
                .iter_mut()
                .filter_map(|(account_id, worker)| {
                    if worker.pause_reason == Some(OfflinePauseReason::Network) {
                        worker.pause_reason = None;
                        worker.dirty.store(true, Ordering::SeqCst);
                        worker.manual_retry.store(true, Ordering::SeqCst);
                        Some((account_id.clone(), worker.wake.clone()))
                    } else {
                        None
                    }
                })
                .collect(),
            Err(_) => return,
        };
        for (account_id, wake) in workers {
            wake.notify_one();
            self.emit_offline_status_async(account_id);
        }
    }

    fn start_offline_worker(self: &Arc<Self>, account_id: String) {
        if self.shared.managed_storage {
            return;
        }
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
        let manual_retry = Arc::new(AtomicBool::new(false));
        let manager = self.clone();
        let account = account_id.clone();
        let wake_task = wake.clone();
        let dirty_task = dirty.clone();
        let manual_retry_task = manual_retry.clone();
        let job = self.runtime.spawn(async move {
            manager
                .offline_account_loop(account, wake_task, dirty_task, manual_retry_task, run_id)
                .await;
        });
        flights.offline_workers.insert(
            account_id,
            OfflineWorker {
                run_id,
                wake,
                dirty,
                manual_retry,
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
        let quarantined = flights
            .offline_quarantined
            .iter()
            .filter(|(account, _)| account_filter.is_none_or(|wanted| wanted == account.as_str()))
            .map(|(account, entries)| (account.clone(), entries.clone()))
            .collect();
        let account_windows = flights
            .account_offline_windows
            .iter()
            .filter(|(account, _)| account_filter.is_none_or(|wanted| wanted == account.as_str()))
            .map(|(account, window)| (account.clone(), *window))
            .collect();
        OfflineRuntimeSnapshot {
            pauses,
            one_shot,
            global_window: flights.offline_window,
            account_windows,
            quarantined,
        }
    }

    /// Records a single-message offline quarantine entry. Returns `false` if
    /// the per-account quarantine cap is already full (signaling a likely
    /// account-wide outage that should pause rather than loop).
    fn record_offline_quarantined(
        &self,
        account_id: &str,
        folder_id: &str,
        message_id: &str,
        code: BodyFailureCode,
    ) -> bool {
        let Ok(mut flights) = self.shared.flights.lock() else {
            return false;
        };
        let entries = flights
            .offline_quarantined
            .entry(account_id.to_owned())
            .or_default();
        if entries.len() >= OFFLINE_QUARANTINE_CAP && !entries.contains_key(message_id) {
            return false;
        }
        entries.insert(message_id.to_owned(), (folder_id.to_owned(), code));
        true
    }

    fn is_offline_quarantined(&self, account_id: &str, message_id: &str) -> bool {
        self.shared.flights.lock().ok().is_some_and(|flights| {
            flights
                .offline_quarantined
                .get(account_id)
                .is_some_and(|entries| entries.contains_key(message_id))
        })
    }

    fn offline_quarantined_count_in_folder(&self, account_id: &str, folder_id: &str) -> u32 {
        self.shared
            .flights
            .lock()
            .ok()
            .and_then(|flights| {
                flights.offline_quarantined.get(account_id).map(|entries| {
                    let count = entries
                        .values()
                        .filter(|(folder, _)| folder == folder_id)
                        .count();
                    u32::try_from(count).unwrap_or(u32::MAX)
                })
            })
            .unwrap_or(0)
    }

    fn has_offline_quarantined_in_folder(&self, account_id: &str, folder_id: &str) -> bool {
        self.offline_quarantined_count_in_folder(account_id, folder_id) > 0
    }

    fn record_offline_cached_id(&self, account_id: &str, message_id: &str) {
        if self.shared.managed_storage {
            return;
        }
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
        let snapshot = self.offline_runtime_snapshot(account_filter);
        let now = chrono::Utc::now();
        let filter = account_filter.map(str::to_owned);
        self.spawn_read(move |service| {
            let mut folders = service.offline_visible_folders(filter.as_deref())?;
            let mut seen: HashSet<String> = folders.iter().map(|f| f.folder_id.clone()).collect();
            for (account, ids) in &snapshot.one_shot {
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
            let mut requests = crate::storage::offline::NetworkScope::default();
            let mut fold_quarantined = |spec: &OfflineFolderSpec,
                                        metrics: &mut OfflineFolderMetrics|
             -> Result<(), AppError> {
                let entries = snapshot.quarantined.get(&spec.account_id);
                requests.count(
                    &service.storage().db,
                    &spec.folder_id,
                    spec.cutoff_after(),
                    metrics,
                    |id| entries.is_some_and(|q| q.contains_key(id)),
                )?;
                let Some(entries) = entries else {
                    return Ok(());
                };
                let mut extra: HashMap<BodyFailureCode, u32> = HashMap::new();

                for (message_id, (folder_id, code)) in entries {
                    if folder_id != &spec.folder_id {
                        continue;
                    }
                    if service
                        .offline_pending_message_size_in(spec, message_id)?
                        .is_some()
                    {
                        *extra.entry(*code).or_insert(0) += 1;
                    }
                }
                if extra.is_empty() {
                    return Ok(());
                }
                let mut extra_total = 0u32;
                for (code, count) in extra {
                    extra_total = extra_total.saturating_add(count);
                    if let Some(existing) =
                        metrics.failure_reasons.iter_mut().find(|r| r.code == code)
                    {
                        existing.count = existing.count.saturating_add(count);
                    } else {
                        metrics
                            .failure_reasons
                            .push(crate::mail::OfflineFailureCount { code, count });
                    }
                }
                metrics.failure_reasons.sort_by_key(|r| r.code.as_db_str());
                metrics.failed = metrics.failed.saturating_add(extra_total);

                Ok(())
            };
            let mut statuses = Vec::with_capacity(folders.len());
            for spec in folders {
                let mut metrics = service.offline_folder_metrics_scoped(&spec)?;
                fold_quarantined(&spec, &mut metrics)?;
                let one = snapshot
                    .one_shot
                    .get(&spec.account_id)
                    .is_some_and(|ids| ids.contains(&spec.folder_id));
                let pause = snapshot.pauses.get(&spec.account_id).copied().flatten();
                statuses.push(build_folder_status(&spec, metrics, one, pause));
            }
            let mut push_active_window = |acct: Option<&str>,
                                          cutoff_after: Option<&str>|
             -> Result<(), AppError> {
                let active_window = service.offline_window_active_metrics(acct, cutoff_after)?;
                for (spec, mut metrics) in active_window {
                    if seen.contains(&spec.folder_id) {
                        continue;
                    }
                    fold_quarantined(&spec, &mut metrics)?;
                    let pause = snapshot.pauses.get(&spec.account_id).copied().flatten();
                    let status = build_folder_status(&spec, metrics, false, pause);
                    if status.phase != FolderOfflinePhase::Idle {
                        statuses.push(status);
                    }
                }
                Ok(())
            };
            if let Some(acct) = filter.as_deref() {
                if let Some(cutoff_after) = snapshot.effective_window(acct).cutoff_rfc3339(now) {
                    push_active_window(Some(acct), cutoff_after.as_deref())?;
                }
            } else if snapshot.account_windows.is_empty() {
                if let Some(cutoff_after) = snapshot.global_window.cutoff_rfc3339(now) {
                    push_active_window(None, cutoff_after.as_deref())?;
                }
            } else {
                for account in service.list()? {
                    if account.connection.backend() == crate::accounts::backend::MailBackend::Local
                    {
                        continue;
                    }
                    if let Some(cutoff_after) =
                        snapshot.effective_window(&account.id).cutoff_rfc3339(now)
                    {
                        push_active_window(Some(&account.id), cutoff_after.as_deref())?;
                    }
                }
            }
            Ok(statuses)
        })
        .await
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
        if let Some(wake) = &self.shared.managed_wake {
            wake.notify_one();
            return;
        }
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
                    flights.effective_offline_window(account_id),
                )
            })
            .unwrap_or_default();
        let cutoff = window.cutoff_rfc3339(chrono::Utc::now());
        let account = account_id.to_owned();
        let snapshot = one_shot.clone();
        let (mut folders, valid) = self
            .spawn_read(move |service| {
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
                Ok((folders, valid))
            })
            .await?;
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
                    flights.effective_offline_window(account_id).is_enabled(),
                )
            })
            .unwrap_or((false, false));
        let folder = spec.folder_id.clone();
        let account = account_id.to_owned();
        let pin = spec.pin();
        self.spawn_read(move |service| {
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
    }

    async fn offline_folder_metrics(
        &self,
        spec: &OfflineFolderSpec,
    ) -> Result<OfflineFolderMetrics, AppError> {
        let spec = spec.clone();
        self.spawn_read(move |service| service.offline_folder_metrics_scoped(&spec))
            .await
    }

    async fn offline_candidates(
        &self,
        spec: &OfflineFolderSpec,
        extra_limit: u32,
    ) -> Result<Vec<String>, AppError> {
        let spec = spec.clone();
        let limit =
            OFFLINE_CANDIDATE_BATCH.saturating_add(extra_limit.min(OFFLINE_QUARANTINE_CAP as u32));
        self.spawn_read(move |service| service.offline_pending_candidates_scoped(&spec, limit))
            .await
    }

    async fn offline_verify_window_complete(&self, message_id: &str) -> Result<bool, AppError> {
        let id = message_id.to_owned();
        self.spawn_read(move |service| service.offline_verify_window_complete(&id))
            .await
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
                let current = service.body_identity(&id)?;
                if current.account_id != account
                    || current.folder_id != folder
                    || !service.body_current(&current)?
                {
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
            | ErrorCode::StorageCorrupt
            | ErrorCode::StorageIncompatible
            | ErrorCode::Internal => {
                OfflineDownloadOutcome::Transient(BodyFailureCode::Storage, None)
            }
            _ => OfflineDownloadOutcome::Transient(BodyFailureCode::Protocol, None),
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
            FlightOutcome::RecordedFailure(code, revision) => {
                if code.is_retryable() {
                    OfflineDownloadOutcome::Transient(code, Some(revision))
                } else {
                    OfflineDownloadOutcome::Permanent
                }
            }
            FlightOutcome::PreservedFailure(code, revision) => {
                if code.is_retryable() {
                    OfflineDownloadOutcome::Transient(code, Some(revision))
                } else if matches!(
                    code,
                    BodyFailureCode::TooLarge | BodyFailureCode::Corrupt | BodyFailureCode::Stale
                ) {
                    OfflineDownloadOutcome::Permanent
                } else {
                    // Partial-upgrade parse failure cannot be written to `messages.offline_failure`
                    // (CHECK-constrained to tooLarge/corrupt/stale), so quarantine per message.
                    OfflineDownloadOutcome::Quarantined(code)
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
        manual_retry: Arc<AtomicBool>,
        run_id: Uuid,
    ) {
        let _guard = OfflineWorkerGuard {
            shared: self.shared.clone(),
            account_id: account_id.clone(),
            run_id,
        };
        let mut failures = 0u32;
        let mut consecutive_protocol_failures = 0u32;
        let mut consecutive_storage_failures = 0u32;
        let mut last_emit: Option<Instant> = None;
        let mut skipped_in_pass: HashSet<String> = HashSet::new();
        let mut protocol_attempts: HashMap<String, (String, u8)> = HashMap::new();
        let mut storage_attempts: HashMap<String, (String, u8)> = HashMap::new();
        'outer: loop {
            if manual_retry.swap(false, Ordering::SeqCst) {
                failures = 0;
                consecutive_protocol_failures = 0;
                consecutive_storage_failures = 0;
                protocol_attempts.clear();
                storage_attempts.clear();
                skipped_in_pass.clear();
                dirty.store(false, Ordering::SeqCst);
            } else if dirty.swap(false, Ordering::SeqCst) {
                skipped_in_pass.clear();
                // Keep in-progress first-pass counts so background wakes (e.g.
                // foreground reads or new headers) cannot reset a failing
                // message's retry budget back to 0.
                protocol_attempts.retain(|id, (_, count)| {
                    *count < 2 || self.is_offline_quarantined(&account_id, id)
                });
                storage_attempts.retain(|id, (_, count)| {
                    *count < 2 || self.is_offline_quarantined(&account_id, id)
                });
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
                    let extra_limit = self
                        .offline_quarantined_count_in_folder(&account_id, &folder.folder_id)
                        .saturating_add(u32::try_from(skipped_in_pass.len()).unwrap_or(u32::MAX));
                    let candidates: Vec<String> =
                        match self.offline_candidates(&folder, extra_limit).await {
                            Ok(ids) => ids
                                .into_iter()
                                .filter(|id| {
                                    !skipped_in_pass.contains(id)
                                        && !self.is_offline_quarantined(&account_id, id)
                                })
                                .collect(),
                            Err(_) => break 'folder,
                        };
                    if candidates.is_empty() {
                        let pending_retry_in_folder = protocol_attempts
                            .iter()
                            .chain(storage_attempts.iter())
                            .any(|(id, (entry_folder, count))| {
                                entry_folder == &folder.folder_id
                                    && *count < 2
                                    && skipped_in_pass.contains(id)
                                    && !self.is_offline_quarantined(&account_id, id)
                            });
                        if folder.pin()
                            && !pending_retry_in_folder
                            && let Ok(metrics) = self.offline_folder_metrics(&folder).await
                        {
                            let failed = metrics.failed > 0
                                || self.has_offline_quarantined_in_folder(
                                    &account_id,
                                    &folder.folder_id,
                                );
                            self.finish_offline_one_shot(&account_id, &folder.folder_id, failed);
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
                                protocol_attempts.remove(&message_id);
                                storage_attempts.remove(&message_id);
                                if matches!(outcome, OfflineDownloadOutcome::Ready) {
                                    consecutive_protocol_failures = 0;
                                    consecutive_storage_failures = 0;
                                }
                                made_progress = true;
                                failures = 0;
                                self.set_offline_pause_state(&account_id, run_id, None);
                                self.maybe_emit_offline_status(&account_id, &mut last_emit)
                                    .await;
                            }
                            OfflineDownloadOutcome::Quarantined(code) => {
                                protocol_attempts.remove(&message_id);
                                storage_attempts.remove(&message_id);
                                if !self.record_offline_quarantined(
                                    &account_id,
                                    &folder.folder_id,
                                    &message_id,
                                    code,
                                ) {
                                    let reason = OfflinePauseReason::Protocol;
                                    let delay = offline_backoff(failures, reason);
                                    failures = failures.saturating_add(1);
                                    self.set_offline_pause_state(&account_id, run_id, Some(reason));
                                    self.emit_offline_status_now(&account_id).await;
                                    wait_offline_wake(&wake, delay).await;
                                    self.set_offline_pause_state(&account_id, run_id, None);
                                    last_emit = None;
                                    continue 'outer;
                                }
                                skipped_in_pass.insert(message_id);
                                made_progress = true;
                                self.maybe_emit_offline_status(&account_id, &mut last_emit)
                                    .await;
                                continue;
                            }
                            OfflineDownloadOutcome::Transient(BodyFailureCode::Protocol, _) => {
                                // Isolate single-message protocol failures so one bad UID never
                                // starves healthy messages/folders, while tripping an account-wide
                                // pause when >= 3 distinct messages fail consecutively (outage).
                                let (_, count) = protocol_attempts
                                    .entry(message_id.clone())
                                    .or_insert_with(|| (folder.folder_id.clone(), 0));
                                let first_hit = *count == 0;
                                *count = count.saturating_add(1);
                                if first_hit {
                                    consecutive_protocol_failures =
                                        consecutive_protocol_failures.saturating_add(1);
                                }
                                let outage = consecutive_protocol_failures >= 3;
                                let cap_exceeded = !outage
                                    && *count >= 2
                                    && !self.record_offline_quarantined(
                                        &account_id,
                                        &folder.folder_id,
                                        &message_id,
                                        BodyFailureCode::Protocol,
                                    );
                                if outage || cap_exceeded {
                                    if outage {
                                        // Do not burn per-message retry budgets during a real
                                        // multi-message outage so healthy mail downloads once
                                        // connectivity/server recovers.
                                        protocol_attempts.retain(|id, (_, c)| {
                                            *c >= 2 || self.is_offline_quarantined(&account_id, id)
                                        });
                                        skipped_in_pass.clear();
                                    }
                                    consecutive_protocol_failures = 0;
                                    let reason = OfflinePauseReason::Protocol;
                                    let delay = offline_backoff(failures, reason);
                                    failures = failures.saturating_add(1);
                                    self.set_offline_pause_state(&account_id, run_id, Some(reason));
                                    self.emit_offline_status_now(&account_id).await;
                                    wait_offline_wake(&wake, delay).await;
                                    self.set_offline_pause_state(&account_id, run_id, None);
                                    last_emit = None;
                                    continue 'outer;
                                }
                                if *count >= 2 {
                                    made_progress = true;
                                }
                                skipped_in_pass.insert(message_id);
                                self.maybe_emit_offline_status(&account_id, &mut last_emit)
                                    .await;
                                continue;
                            }
                            OfflineDownloadOutcome::Transient(BodyFailureCode::Storage, _) => {
                                // Isolate single-message storage failures (for example Windows
                                // Defender quarantining one old spam attachment) so healthy
                                // messages and other folders keep progressing, while tripping
                                // an account-wide storage pause when >= 3 distinct messages
                                // fail consecutively (genuine disk full / read-only / DB outage).
                                let (_, count) = storage_attempts
                                    .entry(message_id.clone())
                                    .or_insert_with(|| (folder.folder_id.clone(), 0));
                                let first_hit = *count == 0;
                                *count = count.saturating_add(1);
                                if first_hit {
                                    consecutive_storage_failures =
                                        consecutive_storage_failures.saturating_add(1);
                                }
                                let outage = consecutive_storage_failures >= 3;
                                let cap_exceeded = !outage
                                    && *count >= 2
                                    && !self.record_offline_quarantined(
                                        &account_id,
                                        &folder.folder_id,
                                        &message_id,
                                        BodyFailureCode::Storage,
                                    );
                                if outage || cap_exceeded {
                                    if outage {
                                        storage_attempts.retain(|id, (_, c)| {
                                            *c >= 2 || self.is_offline_quarantined(&account_id, id)
                                        });
                                        skipped_in_pass.clear();
                                    }
                                    consecutive_storage_failures = 0;
                                    let reason = OfflinePauseReason::Storage;
                                    let delay = offline_backoff(failures, reason);
                                    failures = failures.saturating_add(1);
                                    self.set_offline_pause_state(&account_id, run_id, Some(reason));
                                    self.emit_offline_status_now(&account_id).await;
                                    wait_offline_wake(&wake, delay).await;
                                    self.set_offline_pause_state(&account_id, run_id, None);
                                    last_emit = None;
                                    continue 'outer;
                                }
                                if *count >= 2 {
                                    made_progress = true;
                                }
                                skipped_in_pass.insert(message_id);
                                self.maybe_emit_offline_status(&account_id, &mut last_emit)
                                    .await;
                                continue;
                            }
                            OfflineDownloadOutcome::Transient(code, _) => {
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
                                protocol_attempts.remove(&message_id);
                                storage_attempts.remove(&message_id);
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
            // Prune any first-pass retry entries that were not encountered in
            // this pass (e.g. read in foreground, deleted, moved, paused, or
            // aged out of `offlineWindow`) so they cannot busy-loop Pass 2.
            protocol_attempts.retain(|id, (_, count)| {
                (*count < 2 && skipped_in_pass.contains(id))
                    || self.is_offline_quarantined(&account_id, id)
            });
            storage_attempts.retain(|id, (_, count)| {
                (*count < 2 && skipped_in_pass.contains(id))
                    || self.is_offline_quarantined(&account_id, id)
            });
            // Give any message that hit a first per-message protocol or storage
            // failure one bounded second pass after all healthy folders have been drained.
            let retry_transient: Vec<String> = protocol_attempts
                .iter()
                .chain(storage_attempts.iter())
                .filter(|(id, (_, count))| {
                    *count < 2 && !self.is_offline_quarantined(&account_id, id)
                })
                .map(|(id, _)| id.clone())
                .collect();
            if !retry_transient.is_empty() {
                for id in &retry_transient {
                    skipped_in_pass.remove(id);
                }
                self.emit_offline_status_now(&account_id).await;
                last_emit = None;
                let delay = offline_backoff(0, OfflinePauseReason::Protocol);
                wait_offline_wake(&wake, delay).await;
                continue 'outer;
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
                let extra_limit = self
                    .offline_quarantined_count_in_folder(&account_id, &folder.folder_id)
                    .saturating_add(u32::try_from(skipped_in_pass.len()).unwrap_or(u32::MAX));
                match self.offline_candidates(folder, extra_limit).await {
                    Ok(ids) => {
                        if ids.iter().any(|id| {
                            !skipped_in_pass.contains(id)
                                && !self.is_offline_quarantined(&account_id, id)
                        }) {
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
                        flight.release_claim(&mut service, &flight.token.identity)?;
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
                for quarantined in flights.offline_quarantined.values_mut() {
                    quarantined.retain(|_, (f, _)| f != &folder);
                }
                flights.offline_quarantined.retain(|_, map| !map.is_empty());
                service.offline_clear_folder(&folder)
            })
            .await
            .map_err(|_| internal())??;
        self.notify_offline(&folder.account_id);
        self.emit_offline_status_async(folder.account_id.clone());
        Ok(folder)
    }

    /// Clears every pinned offline body, disables `keep_offline` for all
    /// folders, and resets active per-account offline window overrides (`days7`..`all`)
    /// back to `None` (preserving explicit `Off` overrides). Cancels active offline
    /// flights and workers first, returning `(summary, reset_account_ids)`.
    pub(crate) async fn clear_all_offline_cache(
        self: &Arc<Self>,
    ) -> Result<(Result<OfflineStorageSummary, AppError>, Vec<String>), AppError> {
        let service = self.shared.service.upgrade().ok_or_else(internal)?;
        let shared = self.shared.clone();
        let (summary, accounts, reset_account_ids) = self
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
                        flight.release_claim(&mut service, &flight.token.identity)?;
                    }
                }
                for (_, worker) in flights.offline_workers.drain() {
                    worker.abort.abort();
                }
                for (_, job) in flights.prefetch_accounts.drain() {
                    job.1.abort();
                }
                flights.prefetch_skipped.clear();
                let prefetch_ids: Vec<String> = flights
                    .messages
                    .iter()
                    .filter(|(_, flight)| flight.interruptible && flight.token.prefetch)
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in prefetch_ids {
                    super::interrupt_prefetch(&mut service, &mut flights, &id)?;
                }
                flights.offline_one_shot.clear();
                flights.offline_one_shot_failures.clear();
                flights.offline_quarantined.clear();
                flights.offline_window = OfflineWindow::Off;
                let reset_account_ids = service.reset_enabled_account_offline_windows()?;
                flights
                    .account_offline_windows
                    .retain(|_, window| !window.is_enabled());
                // Account overrides have already committed. Return them even if
                // cache cleanup fails so the host can publish those changes.
                let summary = service
                    .offline_clear_all()
                    .and_then(|_| service.offline_storage_summary());
                Ok::<_, AppError>((summary, accounts, reset_account_ids))
            })
            .await
            .map_err(|_| internal())??;
        for account in accounts {
            self.emit_offline_status_async(account);
        }
        Ok((summary, reset_account_ids))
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
        let (cleared, _) = fixture.manager.clear_all_offline_cache().await.unwrap();
        let cleared = cleared.unwrap();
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

    type FolderReplies = Arc<Mutex<HashMap<(String, u32), Result<Vec<u8>, String>>>>;

    async fn multi_folder_session(
        replies: FolderReplies,
    ) -> (imap::Session, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let (client, server) = tokio::io::duplex(32 * 1024);
        let server_task = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            server
                .get_mut()
                .write_all(b"* OK synthetic\r\n")
                .await
                .unwrap();
            let mut selected = String::new();
            let mut line = String::new();
            loop {
                line.clear();
                let n = server.read_line(&mut line).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                let trimmed = line.trim_end_matches(['\r', '\n']);
                let Some((tag, rest)) = trimmed.split_once(' ') else {
                    break;
                };
                if rest.starts_with("LOGIN ") {
                    let _ = server
                        .get_mut()
                        .write_all(format!("{tag} OK\r\n").as_bytes())
                        .await;
                } else if rest == "CAPABILITY" {
                    let _ = server
                        .get_mut()
                        .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n").as_bytes())
                        .await;
                } else if rest == "NOOP" {
                    let _ = server
                        .get_mut()
                        .write_all(format!("{tag} OK\r\n").as_bytes())
                        .await;
                } else if let Some(mailbox) = rest.strip_prefix("EXAMINE ") {
                    selected = mailbox.trim_matches('"').to_owned();
                    let _ = server
                        .get_mut()
                        .write_all(
                            format!("* 2 EXISTS\r\n* OK [UIDVALIDITY 7]\r\n{tag} OK\r\n")
                                .as_bytes(),
                        )
                        .await;
                } else if let Some(after_uid) = rest.strip_prefix("UID FETCH ") {
                    let uid = after_uid
                        .split_whitespace()
                        .next()
                        .and_then(|v| v.parse::<u32>().ok())
                        .unwrap_or(0);
                    let reply = replies
                        .lock()
                        .unwrap()
                        .get(&(selected.clone(), uid))
                        .cloned();
                    match reply {
                        Some(Ok(bytes)) => {
                            let header =
                                format!("* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n", bytes.len());
                            let _ = server.get_mut().write_all(header.as_bytes()).await;
                            let _ = server.get_mut().write_all(&bytes).await;
                            let _ = server
                                .get_mut()
                                .write_all(format!(")\r\n{tag} OK\r\n").as_bytes())
                                .await;
                        }
                        Some(Err(err_line)) => {
                            let _ = server
                                .get_mut()
                                .write_all(format!("{tag} {err_line}\r\n").as_bytes())
                                .await;
                        }
                        None => {
                            let _ = server
                                .get_mut()
                                .write_all(format!("{tag} NO missing\r\n").as_bytes())
                                .await;
                        }
                    }
                } else if rest == "LOGOUT" {
                    let _ = server
                        .get_mut()
                        .write_all(format!("* BYE\r\n{tag} OK\r\n").as_bytes())
                        .await;
                    break;
                } else {
                    let _ = server
                        .get_mut()
                        .write_all(format!("{tag} OK\r\n").as_bytes())
                        .await;
                }
            }
        });
        let login = crate::imap::ImapLogin {
            host: "imap.example.test".into(),
            port: 993,
            tls: crate::accounts::types::TlsMode::Implicit,
            username: "fixture".into(),
            credential: crate::imap::ProtocolCredential::Password(
                crate::secrets::SecretValue::new("synthetic-password".into()),
            ),
            trusted_certificate: None,
        };
        let session = crate::imap::test_body_session(Box::new(client), &login)
            .await
            .unwrap();
        (session, server_task)
    }

    async fn wait_status_on(
        manager: &BodyManager,
        folder_id: &str,
        condition: impl Fn(&FolderOfflineStatus) -> bool,
    ) -> FolderOfflineStatus {
        timeout(Duration::from_secs(10), async {
            loop {
                let statuses = manager.offline_statuses().await.unwrap();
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

    fn seed_inbox_sent_archive(
        fixture: &Fixture,
    ) -> (String, String, String, String, String, String) {
        use crate::accounts::messages::SyncTarget;
        use crate::imap::FolderStatus;
        use crate::mail::EmailListQuery;
        use crate::sync::{folders::FolderRecord, headers::MessageRecord};

        let mut service = fixture.service.lock().unwrap();
        service
            .store_folders(
                &fixture.account.id,
                &fixture.account.mailbox_source_id,
                &[
                    FolderRecord {
                        remote_name: "INBOX".into(),
                        parent_remote_name: None,
                        name: "INBOX".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Inbox,
                        selectable: true,
                        attributes: Vec::new(),
                        status: Some(FolderStatus {
                            messages: 2,
                            unseen: 2,
                            uid_next: Some(3),
                            uid_validity: Some(7),
                            highest_modseq: None,
                        }),
                    },
                    FolderRecord {
                        remote_name: "Sent".into(),
                        parent_remote_name: None,
                        name: "Sent".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Sent,
                        selectable: true,
                        attributes: Vec::new(),
                        status: Some(FolderStatus {
                            messages: 1,
                            unseen: 0,
                            uid_next: Some(2),
                            uid_validity: Some(7),
                            highest_modseq: None,
                        }),
                    },
                    FolderRecord {
                        remote_name: "Archive".into(),
                        parent_remote_name: None,
                        name: "Archive".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Archive,
                        selectable: true,
                        attributes: Vec::new(),
                        status: Some(FolderStatus {
                            messages: 1,
                            unseen: 0,
                            uid_next: Some(2),
                            uid_validity: Some(7),
                            highest_modseq: None,
                        }),
                    },
                ],
            )
            .unwrap();
        let folders = service
            .sync_folders(&fixture.account.id, &fixture.account.mailbox_source_id)
            .unwrap();
        let folder_id_of = |name: &str| {
            folders
                .iter()
                .find(|(_, remote)| remote == name)
                .unwrap()
                .0
                .clone()
        };
        let inbox_id = folder_id_of("INBOX");
        let sent_id = folder_id_of("Sent");
        let archive_id = folder_id_of("Archive");

        // Make INBOX message 0 (UID 1) newest so it is candidate #0.
        service
            .storage()
            .db
            .execute(
                "UPDATE messages SET received_at = CASE WHEN id = ?1 THEN '2026-10-20T00:00:00.000Z' ELSE '2026-10-19T00:00:00.000Z' END WHERE id IN (?1, ?2)",
                [&fixture.messages[0], &fixture.messages[1]],
            )
            .unwrap();

        let seed_one = |service: &mut AccountService, folder_id: &str, tag: &str| {
            let target = SyncTarget {
                account_id: fixture.account.id.clone(),
                mailbox_source_id: fixture.account.mailbox_source_id.clone(),
                folder_id: folder_id.to_owned(),
                uid_validity: 7,
            };
            service.ensure_generation(&target, "2026-09-19").unwrap();
            service
                .store_message_batch(
                    &target,
                    &[MessageRecord {
                        uid: 1,
                        message_id_header: Some(format!("{tag}@example.test")),
                        original_message_id: None,
                        provider_identity: None,
                        server_received_at: false,
                        sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
                        in_reply_to: None,
                        references_header: None,
                        subject: format!("{tag} msg"),
                        from_name: None,
                        from_address: "fixture@example.test".into(),
                        to_addresses: Vec::new(),
                        cc_addresses: Vec::new(),
                        reply_to_addresses: Vec::new(),
                        received_at: "2026-10-18T00:00:00.000Z".into(),
                        sent_at: None,
                        size: Some(RAW.len() as u32),
                        is_read: false,
                        is_flagged: false,
                        flags: Vec::new(),
                        has_attachment: false,
                        detected_category: crate::mail::MailCategory::personal(),
                        is_code_candidate: false,
                        list_unsubscribe: None,
                    }],
                    1,
                )
                .unwrap();
            service
                .list_emails(&EmailListQuery {
                    folder_id: Some(folder_id.to_owned()),
                    ..EmailListQuery::default()
                })
                .unwrap()
                .items[0]
                .id
                .clone()
        };
        let sent_msg = seed_one(&mut service, &sent_id, "sent");
        let archive_msg = seed_one(&mut service, &archive_id, "archive");
        for fid in [&inbox_id, &sent_id, &archive_id] {
            service
                .set_folder_preferences(&FolderPreferencePatch {
                    folder_id: fid.clone(),
                    keep_offline: Some(true),
                    ..Default::default()
                })
                .unwrap();
        }
        (
            inbox_id,
            sent_id,
            archive_id,
            fixture.messages[0].clone(),
            sent_msg,
            archive_msg,
        )
    }

    #[tokio::test]
    async fn single_message_parse_failure_does_not_block_other_folders_and_allows_manual_retry() {
        const BAD_MIME: &[u8] =
            b"From: bad@example.test\r\nSubject: Bad\r\nContent-Type: multipart/mixed; boundary=absent\r\n\r\nnot a boundary";
        let fixture = fixture(&[Some(BAD_MIME.len() as u32), Some(RAW.len() as u32)]);
        let (inbox_id, sent_id, archive_id, bad_inbox_msg, sent_msg, archive_msg) =
            seed_inbox_sent_archive(&fixture);
        let good_inbox_msg = fixture.messages[1].clone();

        let replies: FolderReplies = Arc::new(Mutex::new(HashMap::from([
            (("INBOX".into(), 1), Ok(BAD_MIME.to_vec())),
            (("INBOX".into(), 2), Ok(RAW.to_vec())),
            (("Sent".into(), 1), Ok(RAW.to_vec())),
            (("Archive".into(), 1), Ok(RAW.to_vec())),
        ])));

        fixture.manager.notify_offline(&fixture.account.id);
        let mut connections = fixture.connections;
        let replies_for_conn = replies.clone();
        let conn_task = tokio::spawn(async move {
            while let Some(request) = connections.recv().await {
                let (sess, _server) = multi_folder_session(replies_for_conn.clone()).await;
                let _ = request.send(Ok(sess));
            }
        });

        let inbox_status = wait_status_on(&fixture.manager, &inbox_id, |s| {
            s.phase == FolderOfflinePhase::Complete && s.done == 1 && s.failed == 1
        })
        .await;
        assert_eq!(
            inbox_status.failure_reasons,
            vec![OfflineFailureCount {
                code: BodyFailureCode::Parse,
                count: 1,
            }]
        );
        let sent_status = wait_status_on(&fixture.manager, &sent_id, |s| {
            s.phase == FolderOfflinePhase::Complete && s.done == 1
        })
        .await;
        assert_eq!(sent_status.failed, 0);
        let archive_status = wait_status_on(&fixture.manager, &archive_id, |s| {
            s.phase == FolderOfflinePhase::Complete && s.done == 1
        })
        .await;
        assert_eq!(archive_status.failed, 0);

        // Verify bad message recorded `parse` (distinct from `protocol`) with `HeadersOnly` so UI shows Retry.
        let bad_detail = fixture
            .service
            .lock()
            .unwrap()
            .get_email(&bad_inbox_msg)
            .unwrap();
        assert_eq!(bad_detail.summary.body_state, BodyState::Failed);
        assert_eq!(bad_detail.body_failure, Some(BodyFailureCode::Parse));
        assert_eq!(
            bad_detail.summary.offline_state,
            crate::mail::OfflineState::HeadersOnly
        );
        // Diagnostics captured render stage, non-zero bytes_received, and non-zero anonymized message alias.
        {
            let events = fixture.diagnostics.lock().unwrap();
            assert!(events.iter().any(|event| matches!(
                event,
                DiagnosticEvent::BodyFetch {
                    mode: BodyFetchMode::Offline,
                    outcome: BodyFetchOutcome::Failed,
                    stage: Some(BodyFetchStage::Render),
                    failure: Some(BodyFailureCode::Parse),
                    bytes_received,
                    message,
                    ..
                } if *bytes_received == BAD_MIME.len() as u64 && *message != 0
            )));
        }
        for ok_id in [&good_inbox_msg, &sent_msg, &archive_msg] {
            let detail = fixture.service.lock().unwrap().get_email(ok_id).unwrap();
            assert_eq!(detail.summary.body_state, BodyState::Ready);
        }

        // Manual retry (`refetch`) still works when the message becomes readable.
        replies
            .lock()
            .unwrap()
            .insert(("INBOX".into(), 1), Ok(RAW.to_vec()));
        let retried = fixture.manager.refetch(bad_inbox_msg).await.unwrap();
        assert_eq!(retried.summary.body_state, BodyState::Ready);
        assert_eq!(retried.body_failure, None);

        conn_task.abort();
    }

    #[tokio::test]
    async fn single_uid_imap_protocol_failure_is_quarantined_without_blocking_account_queue() {
        let fixture = fixture(&[Some(RAW.len() as u32), Some(RAW.len() as u32)]);
        let (inbox_id, sent_id, archive_id, bad_inbox_msg, sent_msg, archive_msg) =
            seed_inbox_sent_archive(&fixture);
        let good_inbox_msg = fixture.messages[1].clone();

        // INBOX UID 1 persistently fails with IMAP protocol rejection while every other UID succeeds.
        let replies: FolderReplies = Arc::new(Mutex::new(HashMap::from([
            (("INBOX".into(), 1), Err("NO broken message".into())),
            (("INBOX".into(), 2), Ok(RAW.to_vec())),
            (("Sent".into(), 1), Ok(RAW.to_vec())),
            (("Archive".into(), 1), Ok(RAW.to_vec())),
        ])));

        fixture.manager.notify_offline(&fixture.account.id);
        let mut connections = fixture.connections;
        let replies_for_conn = replies.clone();
        let conn_task = tokio::spawn(async move {
            while let Some(request) = connections.recv().await {
                let (sess, _server) = multi_folder_session(replies_for_conn.clone()).await;
                let _ = request.send(Ok(sess));
            }
        });

        let inbox_status = wait_status_on(&fixture.manager, &inbox_id, |s| {
            s.phase == FolderOfflinePhase::Complete && s.done == 1 && s.failed == 1
        })
        .await;
        assert_eq!(inbox_status.pause_reason, None);
        assert_eq!(inbox_status.estimated_bytes, 0);
        assert_eq!(
            inbox_status.failure_reasons,
            vec![OfflineFailureCount {
                code: BodyFailureCode::Protocol,
                count: 1,
            }]
        );
        wait_status_on(&fixture.manager, &sent_id, |s| {
            s.phase == FolderOfflinePhase::Complete && s.done == 1
        })
        .await;
        wait_status_on(&fixture.manager, &archive_id, |s| {
            s.phase == FolderOfflinePhase::Complete && s.done == 1
        })
        .await;
        for ok_id in [&good_inbox_msg, &sent_msg, &archive_msg] {
            let detail = fixture.service.lock().unwrap().get_email(ok_id).unwrap();
            assert_eq!(detail.summary.body_state, BodyState::Ready);
        }

        // Across a simulated restart, untried `missing` rows sort ahead of previously failed `protocol` rows.
        {
            let service = fixture.service.lock().unwrap();
            service
                .storage()
                .db
                .execute(
                    "UPDATE messages SET body_state = 'missing', body_failure = NULL WHERE id = ?1",
                    [&good_inbox_msg],
                )
                .unwrap();
            let candidates = service
                .storage()
                .offline_pending_candidates(&inbox_id, 10)
                .unwrap();
            assert_eq!(
                candidates.first().map(String::as_str),
                Some(good_inbox_msg.as_str()),
                "missing messages must be prioritized ahead of previously failed protocol rows"
            );
        }

        // Manual retry clears quarantine and downloads once the server recovers.
        replies
            .lock()
            .unwrap()
            .insert(("INBOX".into(), 1), Ok(RAW.to_vec()));
        let retried = fixture.manager.refetch(bad_inbox_msg).await.unwrap();
        assert_eq!(retried.summary.body_state, BodyState::Ready);

        conn_task.abort();
    }

    #[tokio::test]
    async fn per_account_offline_window_overrides_global_default_and_isolates_clear_and_cancel() {
        let mut fixture = fixture(&[Some(RAW.len() as u32)]);
        let (account_b, target_b, messages_b) = {
            let mut service = fixture.service.lock().unwrap();
            let acct_b = crate::sync::bodies::tests::create_account(&mut service, "personal");
            let (target_b, msgs_b) =
                crate::sync::bodies::tests::seed(&mut service, &acct_b, &[Some(RAW.len() as u32)]);
            (acct_b, target_b, msgs_b)
        };
        let acct_a = fixture.account.id.clone();
        let acct_b = account_b.id.clone();

        let set_acct_window = |acct_id: &str, window: Option<OfflineWindow>| {
            let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            {
                let mut service = fixture.service.lock().unwrap();
                service
                    .storage_mut()
                    .set_account_offline_window(acct_id, window, &now)
                    .unwrap();
            }
            fixture
                .manager
                .set_account_offline_window(acct_id, window)
                .unwrap();
        };

        // 1. Global Off + Account A explicit All + Account B inheriting (None):
        //    only Account A has an enabled offline window and work folders.
        fixture
            .manager
            .set_offline_window(OfflineWindow::Off, 1)
            .unwrap();
        set_acct_window(&acct_a, Some(OfflineWindow::All));
        set_acct_window(&acct_b, None);
        assert_eq!(
            fixture
                .manager
                .shared
                .flights
                .lock()
                .unwrap()
                .effective_offline_window(&acct_a),
            OfflineWindow::All
        );
        assert_eq!(
            fixture
                .manager
                .shared
                .flights
                .lock()
                .unwrap()
                .effective_offline_window(&acct_b),
            OfflineWindow::Off
        );
        let work_a = fixture.manager.offline_work_folders(&acct_a).await.unwrap();
        let work_b = fixture.manager.offline_work_folders(&acct_b).await.unwrap();
        assert_eq!(work_a.len(), 1);
        assert_eq!(work_a[0].folder_id, fixture.target.folder_id);
        assert!(work_a[0].is_window_only());
        assert!(work_b.is_empty());

        // 2. Global Days30 + Account A explicit All + Account B explicit Off:
        //    Account B stays Off and its work folders stay empty.
        set_acct_window(&acct_b, Some(OfflineWindow::Off));
        fixture
            .manager
            .set_offline_window(OfflineWindow::Days30, 2)
            .unwrap();
        assert_eq!(
            fixture
                .manager
                .shared
                .flights
                .lock()
                .unwrap()
                .effective_offline_window(&acct_a),
            OfflineWindow::All
        );
        assert_eq!(
            fixture
                .manager
                .shared
                .flights
                .lock()
                .unwrap()
                .effective_offline_window(&acct_b),
            OfflineWindow::Off
        );
        assert!(
            fixture
                .manager
                .offline_work_folders(&acct_b)
                .await
                .unwrap()
                .is_empty()
        );

        // 3. Register an active unjoined window flight on Account A and one on Account B
        //    (after temporarily enabling Account B via inheritance).
        set_acct_window(&acct_b, None);
        let flight_a = super::super::register(
            fixture.manager.shared.clone(),
            fixture.manager.runtime.clone(),
            &fixture.messages[0],
            ReadMode::Offline { pin: false },
            Instant::now(),
        )
        .unwrap();
        assert!(flight_a.is_some());
        let flight_b = super::super::register(
            fixture.manager.shared.clone(),
            fixture.manager.runtime.clone(),
            &messages_b[0],
            ReadMode::Offline { pin: false },
            Instant::now(),
        )
        .unwrap();
        assert!(flight_b.is_some());

        // Turning global window Off cancels inheriting Account B's unjoined window flight,
        // while preserving explicit-override Account A's active flight.
        fixture
            .manager
            .set_offline_window(OfflineWindow::Off, 3)
            .unwrap();
        {
            let flights = fixture.manager.shared.flights.lock().unwrap();
            assert!(
                flights.messages.contains_key(&fixture.messages[0]),
                "explicit override account flight must survive global Off"
            );
            assert!(
                !flights.messages.contains_key(&messages_b[0]),
                "inheriting account flight must cancel on global Off"
            );
        }

        // Turning Account A's override to Some(Off) cancels Account A's unjoined window flight.
        set_acct_window(&acct_a, Some(OfflineWindow::Off));
        {
            let flights = fixture.manager.shared.flights.lock().unwrap();
            assert!(
                !flights.messages.contains_key(&fixture.messages[0]),
                "per-account Off must cancel that account's unjoined window flight"
            );
        }

        // 4. clear_all_offline_cache resets enabled overrides (Some(All) -> None) in SQLite &
        //    BodyManager while preserving explicit Some(Off) overrides.
        set_acct_window(&acct_a, Some(OfflineWindow::All));
        set_acct_window(&acct_b, Some(OfflineWindow::Off));
        let (cleared, reset_ids) = fixture.manager.clear_all_offline_cache().await.unwrap();
        cleared.unwrap();
        assert_eq!(reset_ids, vec![acct_a.clone()]);
        {
            let service = fixture.service.lock().unwrap();
            assert_eq!(service.get(&acct_a).unwrap().offline_window, None);
            assert_eq!(
                service.get(&acct_b).unwrap().offline_window,
                Some(OfflineWindow::Off)
            );
        }
        {
            let flights = fixture.manager.shared.flights.lock().unwrap();
            assert_eq!(flights.offline_window, OfflineWindow::Off);
            assert!(!flights.account_offline_windows.contains_key(&acct_a));
            assert_eq!(
                flights.account_offline_windows.get(&acct_b).copied(),
                Some(OfflineWindow::Off)
            );
        }
        let _ = (target_b, &mut fixture.connections);
    }

    #[test]
    fn catch_render_panic_converts_unexpected_parser_panic_to_parse_error() {
        let result =
            super::super::catch_render_panic(|| -> Result<_, crate::mail::render::RenderError> {
                panic!("simulated malformed MIME parser panic");
            });
        assert!(matches!(
            result,
            Err(crate::mail::render::RenderError::Protocol)
        ));
    }

    fn obstruct_blob_path(fixture: &Fixture, raw: &[u8]) -> std::path::PathBuf {
        use sha2::{Digest, Sha256};
        let hash = format!("{:x}", Sha256::digest(raw));
        let blobs_root = fixture
            .service
            .lock()
            .unwrap()
            .body_blobs()
            .root_path()
            .to_path_buf();
        let shard = blobs_root.join(&hash[..2]);
        std::fs::create_dir_all(&shard).unwrap();
        let target = shard.join(&hash);
        // Write mismatched content at the destination path so `BlobStore::put`
        // deterministically returns `ErrorCode::StorageUnavailable` for this payload only.
        std::fs::write(&target, b"blocked").unwrap();
        target
    }

    #[tokio::test]
    async fn single_message_storage_failure_is_quarantined_without_starving_other_folders() {
        const BLOCKED_RAW: &[u8] =
            b"From: blocked@example.test\r\nSubject: Blocked\r\n\r\nblocked by scanner";
        let fixture = fixture(&[Some(BLOCKED_RAW.len() as u32), Some(RAW.len() as u32)]);
        let (inbox_id, sent_id, archive_id, blocked_inbox_msg, sent_msg, archive_msg) =
            seed_inbox_sent_archive(&fixture);
        let good_inbox_msg = fixture.messages[1].clone();
        let obstruction = obstruct_blob_path(&fixture, BLOCKED_RAW);

        let replies: FolderReplies = Arc::new(Mutex::new(HashMap::from([
            (("INBOX".into(), 1), Ok(BLOCKED_RAW.to_vec())),
            (("INBOX".into(), 2), Ok(RAW.to_vec())),
            (("Sent".into(), 1), Ok(RAW.to_vec())),
            (("Archive".into(), 1), Ok(RAW.to_vec())),
        ])));

        fixture.manager.notify_offline(&fixture.account.id);
        let mut connections = fixture.connections;
        let replies_for_conn = replies.clone();
        let conn_task = tokio::spawn(async move {
            while let Some(request) = connections.recv().await {
                let (sess, _server) = multi_folder_session(replies_for_conn.clone()).await;
                let _ = request.send(Ok(sess));
            }
        });

        let inbox_status = wait_status_on(&fixture.manager, &inbox_id, |s| {
            s.phase == FolderOfflinePhase::Complete && s.done == 1 && s.failed == 1
        })
        .await;
        assert_eq!(inbox_status.pause_reason, None);
        assert_eq!(inbox_status.estimated_bytes, 0);
        assert_eq!(
            inbox_status.failure_reasons,
            vec![OfflineFailureCount {
                code: BodyFailureCode::Storage,
                count: 1,
            }]
        );
        wait_status_on(&fixture.manager, &sent_id, |s| {
            s.phase == FolderOfflinePhase::Complete && s.done == 1
        })
        .await;
        wait_status_on(&fixture.manager, &archive_id, |s| {
            s.phase == FolderOfflinePhase::Complete && s.done == 1
        })
        .await;
        for ok_id in [&good_inbox_msg, &sent_msg, &archive_msg] {
            let detail = fixture.service.lock().unwrap().get_email(ok_id).unwrap();
            assert_eq!(detail.summary.body_state, BodyState::Ready);
        }

        // Clearing the storage obstruction and invoking manual retry recovers the quarantined email.
        std::fs::remove_file(&obstruction).unwrap();
        fixture.manager.retry_offline(&fixture.account.id, true);
        let recovered = wait_status_on(&fixture.manager, &inbox_id, |s| {
            s.phase == FolderOfflinePhase::Complete && s.done == 2 && s.failed == 0
        })
        .await;
        assert_eq!(recovered.pause_reason, None);
        let detail = fixture
            .service
            .lock()
            .unwrap()
            .get_email(&blocked_inbox_msg)
            .unwrap();
        assert_eq!(detail.summary.body_state, BodyState::Ready);

        conn_task.abort();
    }

    #[tokio::test]
    async fn consecutive_storage_failures_pause_account_and_manual_retry_resumes_immediately() {
        const RAW_1: &[u8] = b"From: a@example.test\r\nSubject: One\r\n\r\npayload-1";
        const RAW_2: &[u8] = b"From: b@example.test\r\nSubject: Two\r\n\r\npayload-2";
        const RAW_3: &[u8] = b"From: c@example.test\r\nSubject: Three\r\n\r\npayload-3";
        let fixture = fixture(&[
            Some(RAW_1.len() as u32),
            Some(RAW_2.len() as u32),
            Some(RAW_3.len() as u32),
        ]);
        enable_keep_offline(&fixture);
        let ob1 = obstruct_blob_path(&fixture, RAW_1);
        let ob2 = obstruct_blob_path(&fixture, RAW_2);
        let ob3 = obstruct_blob_path(&fixture, RAW_3);

        let replies: FolderReplies = Arc::new(Mutex::new(HashMap::from([
            (("INBOX".into(), 1), Ok(RAW_1.to_vec())),
            (("INBOX".into(), 2), Ok(RAW_2.to_vec())),
            (("INBOX".into(), 3), Ok(RAW_3.to_vec())),
        ])));

        fixture.manager.notify_offline(&fixture.account.id);
        let mut connections = fixture.connections;
        let replies_for_conn = replies.clone();
        let conn_task = tokio::spawn(async move {
            while let Some(request) = connections.recv().await {
                let (sess, _server) = multi_folder_session(replies_for_conn.clone()).await;
                let _ = request.send(Ok(sess));
            }
        });

        let paused = wait_status_on(&fixture.manager, &fixture.target.folder_id, |s| {
            s.phase == FolderOfflinePhase::Paused
                && s.pause_reason == Some(OfflinePauseReason::Storage)
        })
        .await;
        assert_eq!(paused.done, 0);
        // Probe messages must NOT be falsely quarantined during a real multi-message outage.
        assert_eq!(
            fixture.manager.offline_quarantined_count_in_folder(
                &fixture.account.id,
                &fixture.target.folder_id
            ),
            0
        );

        // Restore storage and trigger manual retry: all 3 messages complete cleanly.
        std::fs::remove_file(&ob1).unwrap();
        std::fs::remove_file(&ob2).unwrap();
        std::fs::remove_file(&ob3).unwrap();
        fixture.manager.retry_offline(&fixture.account.id, true);

        let complete = wait_status_on(&fixture.manager, &fixture.target.folder_id, |s| {
            s.phase == FolderOfflinePhase::Complete && s.done == 3 && s.failed == 0
        })
        .await;
        assert_eq!(complete.pause_reason, None);

        conn_task.abort();
    }
}
