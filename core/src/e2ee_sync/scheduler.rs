//! Silent background sync scheduler for E2EE configuration sync.
//!
//! State machine:
//!   Idle --(DirtySignal)--> Debouncing (10s debounce / 30s max-wait) --> Running (single-flight)
//! Plus:
//! - Cold-start 5s delayed sync
//! - Foreground 15-minute lightweight remote probe
//! - Foreground wakeup probe (> 2m since last probe)
//! - Graceful exit flush (3s bounded timeout)
//! - Exponential transient error backoff (30s -> 2m -> 10m -> 30m)

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use crate::sync::cadence::Activity;

pub const COLD_START_DELAY: Duration = Duration::from_secs(5);
pub const DEBOUNCE_DELAY: Duration = Duration::from_secs(10);
pub const MAX_WAIT_DELAY: Duration = Duration::from_secs(30);
pub const FOREGROUND_PROBE_INTERVAL: Duration = Duration::from_secs(15 * 60);
pub const WAKEUP_MIN_GAP: Duration = Duration::from_secs(2 * 60);
pub const EXIT_FLUSH_TIMEOUT: Duration = Duration::from_secs(3);

const BACKOFF_STEPS: &[Duration] = &[
    Duration::from_secs(30),
    Duration::from_secs(120),
    Duration::from_secs(600),
    Duration::from_secs(1800),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncRunKind {
    ColdStart,
    DebouncedDirty,
    ForegroundProbe,
    ExitFlush,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncRunOutcome {
    Succeeded,
    Skipped,
    TransientFailure { retry_after: Option<Duration> },
    FatalFailure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchedulerCommand {
    Dirty,
    ActivityChanged(Activity),
    ResetBackoff,
    FlushNow,
    Stop,
}

pub type SyncRunner =
    Arc<dyn Fn(SyncRunKind) -> Pin<Box<dyn Future<Output = SyncRunOutcome> + Send>> + Send + Sync>;

#[derive(Clone, Copy, Debug)]
pub struct SchedulerTimings {
    pub cold_start: Duration,
    pub debounce: Duration,
    pub max_wait: Duration,
    pub foreground_probe: Duration,
    pub wakeup_min_gap: Duration,
}

impl Default for SchedulerTimings {
    fn default() -> Self {
        Self {
            cold_start: COLD_START_DELAY,
            debounce: DEBOUNCE_DELAY,
            max_wait: MAX_WAIT_DELAY,
            foreground_probe: FOREGROUND_PROBE_INTERVAL,
            wakeup_min_gap: WAKEUP_MIN_GAP,
        }
    }
}

struct SharedState {
    debouncing: bool,
    running: bool,
    pending_dirty: bool,
}

pub struct CloudSyncScheduler {
    tx: mpsc::UnboundedSender<SchedulerCommand>,
    shared: Arc<Mutex<SharedState>>,
    flush_done: Arc<Notify>,
    abort: Mutex<Option<AbortHandle>>,
}

impl CloudSyncScheduler {
    pub fn spawn(
        runtime: &Handle,
        timings: SchedulerTimings,
        runner: SyncRunner,
        on_debouncing_changed: Arc<dyn Fn(bool) + Send + Sync>,
    ) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Mutex::new(SharedState {
            debouncing: false,
            running: false,
            pending_dirty: false,
        }));
        let flush_done = Arc::new(Notify::new());
        let handle = runtime.spawn(run_loop(
            rx,
            timings,
            runner,
            shared.clone(),
            flush_done.clone(),
            on_debouncing_changed,
        ));
        Self {
            tx,
            shared,
            flush_done,
            abort: Mutex::new(Some(handle.abort_handle())),
        }
    }

    pub fn notify_dirty(&self) {
        let _ = self.tx.send(SchedulerCommand::Dirty);
    }

    pub fn set_activity(&self, activity: Activity) {
        let _ = self.tx.send(SchedulerCommand::ActivityChanged(activity));
    }

    pub fn reset_backoff(&self) {
        let _ = self.tx.send(SchedulerCommand::ResetBackoff);
    }

    pub fn is_debouncing(&self) -> bool {
        self.shared.lock().map(|s| s.debouncing).unwrap_or(false)
    }

    pub async fn flush_on_exit(&self, budget: Duration) {
        let needs_flush = self
            .shared
            .lock()
            .map(|s| s.debouncing || s.running || s.pending_dirty)
            .unwrap_or(false);
        if !needs_flush {
            return;
        }
        let notified = self.flush_done.notified();
        let _ = self.tx.send(SchedulerCommand::FlushNow);
        let _ = tokio::time::timeout(budget, notified).await;
    }

    pub fn shutdown(&self) -> Vec<AbortHandle> {
        let _ = self.tx.send(SchedulerCommand::Stop);
        if let Ok(mut guard) = self.abort.lock()
            && let Some(h) = guard.take()
        {
            h.abort();
            return vec![h];
        }
        Vec::new()
    }
}

async fn run_loop(
    mut rx: mpsc::UnboundedReceiver<SchedulerCommand>,
    timings: SchedulerTimings,
    runner: SyncRunner,
    shared: Arc<Mutex<SharedState>>,
    flush_done: Arc<Notify>,
    on_debouncing_changed: Arc<dyn Fn(bool) + Send + Sync>,
) {
    let mut activity = Activity::Active;
    let mut cold_start_deadline: Option<Instant> = Some(Instant::now() + timings.cold_start);
    let mut debounce_deadline: Option<Instant> = None;
    let mut max_wait_deadline: Option<Instant> = None;
    let mut backoff_deadline: Option<Instant> = None;
    let mut backoff_index: usize = 0;
    let mut fatal_paused = false;
    let mut last_probe_at = Instant::now();
    let mut next_probe_deadline: Option<Instant> = Some(Instant::now() + timings.foreground_probe);

    let set_debouncing = |val: bool| {
        let changed = if let Ok(mut st) = shared.lock() {
            let prev = st.debouncing;
            st.debouncing = val;
            prev != val
        } else {
            false
        };
        if changed {
            on_debouncing_changed(val);
        }
    };

    loop {
        let effective_dirty_deadline = match (debounce_deadline, max_wait_deadline) {
            (Some(d), Some(m)) => Some(d.min(m)),
            (Some(d), None) => Some(d),
            (None, Some(m)) => Some(m),
            (None, None) => None,
        };

        let next_timer: Option<(Instant, SyncRunKind)> = if fatal_paused {
            None
        } else {
            let mut candidates: Vec<(Instant, SyncRunKind)> = Vec::new();
            if let Some(t) = cold_start_deadline {
                candidates.push((t, SyncRunKind::ColdStart));
            }
            if let Some(t) = effective_dirty_deadline {
                let effective = backoff_deadline.map(|b| b.max(t)).unwrap_or(t);
                candidates.push((effective, SyncRunKind::DebouncedDirty));
            } else if let Some(b) = backoff_deadline {
                candidates.push((b, SyncRunKind::DebouncedDirty));
            }
            if activity == Activity::Active
                && let Some(p) = next_probe_deadline
            {
                let effective = backoff_deadline.map(|b| b.max(p)).unwrap_or(p);
                candidates.push((effective, SyncRunKind::ForegroundProbe));
            }
            candidates.into_iter().min_by_key(|(t, _)| *t)
        };

        let triggered: Option<SyncRunKind> = match next_timer {
            Some((deadline, kind)) => {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => Some(kind),
                    cmd = rx.recv() => {
                        match cmd {
                            None | Some(SchedulerCommand::Stop) => break,
                            Some(SchedulerCommand::Dirty) => {
                                let now = Instant::now();
                                debounce_deadline = Some(now + timings.debounce);
                                if max_wait_deadline.is_none() {
                                    max_wait_deadline = Some(now + timings.max_wait);
                                }
                                set_debouncing(true);
                                None
                            }
                            Some(SchedulerCommand::ActivityChanged(next)) => {
                                let woke = activity != Activity::Active && next == Activity::Active;
                                activity = next;
                                if woke && !fatal_paused && last_probe_at.elapsed() >= timings.wakeup_min_gap {
                                    Some(SyncRunKind::ForegroundProbe)
                                } else {
                                    None
                                }
                            }
                            Some(SchedulerCommand::ResetBackoff) => {
                                backoff_deadline = None;
                                backoff_index = 0;
                                fatal_paused = false;
                                None
                            }
                            Some(SchedulerCommand::FlushNow) => {
                                if debounce_deadline.is_some() || max_wait_deadline.is_some() {
                                    Some(SyncRunKind::ExitFlush)
                                } else {
                                    flush_done.notify_waiters();
                                    None
                                }
                            }
                        }
                    }
                }
            }
            None => match rx.recv().await {
                None | Some(SchedulerCommand::Stop) => break,
                Some(SchedulerCommand::Dirty) => {
                    let now = Instant::now();
                    debounce_deadline = Some(now + timings.debounce);
                    if max_wait_deadline.is_none() {
                        max_wait_deadline = Some(now + timings.max_wait);
                    }
                    set_debouncing(true);
                    None
                }
                Some(SchedulerCommand::ActivityChanged(next)) => {
                    let woke = activity != Activity::Active && next == Activity::Active;
                    activity = next;
                    if woke && !fatal_paused && last_probe_at.elapsed() >= timings.wakeup_min_gap {
                        Some(SyncRunKind::ForegroundProbe)
                    } else {
                        None
                    }
                }
                Some(SchedulerCommand::ResetBackoff) => {
                    backoff_deadline = None;
                    backoff_index = 0;
                    fatal_paused = false;
                    None
                }
                Some(SchedulerCommand::FlushNow) => {
                    flush_done.notify_waiters();
                    None
                }
            },
        };

        let Some(run_kind) = triggered else {
            continue;
        };

        match run_kind {
            SyncRunKind::ColdStart => cold_start_deadline = None,
            SyncRunKind::DebouncedDirty | SyncRunKind::ExitFlush => {
                debounce_deadline = None;
                max_wait_deadline = None;
                set_debouncing(false);
            }
            SyncRunKind::ForegroundProbe => {}
        }

        if let Ok(mut st) = shared.lock() {
            st.running = true;
            st.pending_dirty = false;
        }

        // Run single-flight while draining incoming commands so new Dirty events
        // arriving mid-sync are captured into `pending_dirty` and never lost.
        let mut fut = (runner)(run_kind);
        let mut stop_after = false;
        let outcome = loop {
            tokio::select! {
                res = &mut fut => break res,
                cmd = rx.recv() => {
                    match cmd {
                        None | Some(SchedulerCommand::Stop) => {
                            stop_after = true;
                        }
                        Some(SchedulerCommand::Dirty) => {
                            if let Ok(mut st) = shared.lock() {
                                st.pending_dirty = true;
                            }
                        }
                        Some(SchedulerCommand::ActivityChanged(next)) => {
                            activity = next;
                        }
                        Some(SchedulerCommand::ResetBackoff) => {
                            backoff_deadline = None;
                            backoff_index = 0;
                            fatal_paused = false;
                        }
                        Some(SchedulerCommand::FlushNow) => {}
                    }
                }
            }
        };

        let had_pending = if let Ok(mut st) = shared.lock() {
            st.running = false;
            let p = st.pending_dirty;
            st.pending_dirty = false;
            p
        } else {
            false
        };

        let now = Instant::now();
        last_probe_at = now;
        next_probe_deadline = Some(now + timings.foreground_probe);

        match outcome {
            SyncRunOutcome::Succeeded | SyncRunOutcome::Skipped => {
                backoff_deadline = None;
                backoff_index = 0;
                fatal_paused = false;
            }
            SyncRunOutcome::TransientFailure { retry_after } => {
                let normal_wait = BACKOFF_STEPS[backoff_index.min(BACKOFF_STEPS.len() - 1)];
                backoff_index = (backoff_index + 1).min(BACKOFF_STEPS.len() - 1);
                let wait = retry_after
                    .map(|ra| {
                        ra.clamp(Duration::from_secs(30), Duration::from_secs(3600))
                            .max(normal_wait)
                    })
                    .unwrap_or(normal_wait);
                backoff_deadline = Some(now + wait);
            }
            SyncRunOutcome::FatalFailure => {
                fatal_paused = true;
            }
        }

        if run_kind == SyncRunKind::ExitFlush {
            flush_done.notify_waiters();
        }
        if stop_after {
            break;
        }
        if had_pending {
            debounce_deadline = Some(now + timings.debounce);
            max_wait_deadline = Some(now + timings.max_wait);
            set_debouncing(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(start_paused = true)]
    async fn debounce_batches_rapid_changes_and_respects_max_wait() {
        let runs = Arc::new(AtomicUsize::new(0));
        let runs_bg = runs.clone();
        let runner: SyncRunner = Arc::new(move |kind| {
            let runs = runs_bg.clone();
            Box::pin(async move {
                if kind == SyncRunKind::DebouncedDirty {
                    runs.fetch_add(1, Ordering::SeqCst);
                }
                SyncRunOutcome::Succeeded
            })
        });
        let timings = SchedulerTimings {
            cold_start: Duration::from_secs(3600),
            debounce: Duration::from_secs(10),
            max_wait: Duration::from_secs(30),
            foreground_probe: Duration::from_secs(3600),
            wakeup_min_gap: Duration::from_secs(120),
        };
        let sched = CloudSyncScheduler::spawn(
            &tokio::runtime::Handle::current(),
            timings,
            runner,
            Arc::new(|_| {}),
        );

        // Rapid edits every 4s for 12s -> debounced into a single push after quiet 10s.
        sched.notify_dirty();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(4)).await;
        tokio::task::yield_now().await;
        sched.notify_dirty();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(4)).await;
        tokio::task::yield_now().await;
        sched.notify_dirty();
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::SeqCst), 0);

        tokio::time::advance(Duration::from_secs(10)).await;
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        // Continuous edits every 8s must still fire at Max-Wait (30s).
        for _ in 0..4 {
            sched.notify_dirty();
            tokio::task::yield_now().await;
            tokio::time::advance(Duration::from_secs(8)).await;
            tokio::task::yield_now().await;
        }
        assert_eq!(runs.load(Ordering::SeqCst), 2);

        sched.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn exit_flush_triggers_pending_debounced_sync_immediately() {
        let flushes = Arc::new(AtomicUsize::new(0));
        let flushes_bg = flushes.clone();
        let runner: SyncRunner = Arc::new(move |kind| {
            let flushes = flushes_bg.clone();
            Box::pin(async move {
                if kind == SyncRunKind::ExitFlush {
                    flushes.fetch_add(1, Ordering::SeqCst);
                }
                SyncRunOutcome::Succeeded
            })
        });
        let timings = SchedulerTimings {
            cold_start: Duration::from_secs(3600),
            debounce: Duration::from_secs(10),
            max_wait: Duration::from_secs(30),
            foreground_probe: Duration::from_secs(3600),
            wakeup_min_gap: Duration::from_secs(120),
        };
        let sched = CloudSyncScheduler::spawn(
            &tokio::runtime::Handle::current(),
            timings,
            runner,
            Arc::new(|_| {}),
        );

        sched.notify_dirty();
        tokio::task::yield_now().await;
        sched.flush_on_exit(Duration::from_secs(3)).await;
        assert_eq!(flushes.load(Ordering::SeqCst), 1);
        sched.shutdown();
    }

    #[tokio::test(start_paused = true)]
    async fn rate_limited_transient_failure_honours_retry_after_without_pausing_fatally() {
        let runs = Arc::new(AtomicUsize::new(0));
        let runs_bg = runs.clone();
        let runner: SyncRunner = Arc::new(move |_kind| {
            let runs = runs_bg.clone();
            Box::pin(async move {
                let n = runs.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    SyncRunOutcome::TransientFailure {
                        retry_after: Some(Duration::from_secs(120)),
                    }
                } else {
                    SyncRunOutcome::Succeeded
                }
            })
        });
        let timings = SchedulerTimings {
            cold_start: Duration::from_secs(5),
            debounce: Duration::from_secs(10),
            max_wait: Duration::from_secs(30),
            foreground_probe: Duration::from_secs(3600),
            wakeup_min_gap: Duration::from_secs(120),
        };
        let sched = CloudSyncScheduler::spawn(
            &tokio::runtime::Handle::current(),
            timings,
            runner,
            Arc::new(|_| {}),
        );

        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(5)).await;
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        // Must wait for the full 120s Retry-After (longer than the 30s initial backoff step).
        tokio::time::advance(Duration::from_secs(60)).await;
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        tokio::time::advance(Duration::from_secs(60)).await;
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::SeqCst), 2);

        sched.shutdown();
    }
}
