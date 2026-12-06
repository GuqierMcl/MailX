//! The serial POP3 worker.
//!
//! One account owns one task and one session at a time. The task opens a
//! connection, reads CAPA, stores the result and closes the connection; it
//! never opens a second connection and never goes through `SyncManager`, so no
//! IMAP command, IDLE watcher or body download can reach a POP3 endpoint.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use tokio::{sync::Notify, task::JoinHandle, time::sleep};

use crate::{
    accounts::{AccountService, backend::MailBackend, lock_service, sync_plan::PlanError},
    pop3::{self, Pop3Error},
    storage::pop3::Pop3ServerCapabilities,
};

/// Wait between rounds while the app is in front.
const ACTIVE_INTERVAL: Duration = Duration::from_secs(60);
/// Wait between rounds in the background. POP3 has no IDLE and every round
/// logs in again, so it polls less often than IMAP.
const BACKGROUND_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Retry delay after a transient failure.
const MAX_BACKOFF: Duration = Duration::from_secs(5 * 60);

struct Worker {
    task: JoinHandle<()>,
    wake: Arc<Notify>,
}

/// Owns every POP3 account's worker. Separate from `SyncManager`, which never
/// sees a POP3 account.
pub(crate) struct Pop3Manager {
    service: Weak<Mutex<AccountService>>,
    runtime: tokio::runtime::Handle,
    retired: Mutex<HashSet<String>>,
    workers: Mutex<HashMap<String, Worker>>,
    activity: tokio::sync::watch::Sender<crate::sync::cadence::Activity>,
}

impl Pop3Manager {
    pub(crate) fn new(
        service: &Arc<Mutex<AccountService>>,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self {
            service: Arc::downgrade(service),
            runtime,
            retired: Mutex::new(HashSet::new()),
            workers: Mutex::new(HashMap::new()),
            activity: tokio::sync::watch::channel(crate::sync::cadence::Activity::default()).0,
        }
    }

    /// Reuses the sync manager's idea of whether the app is in front.
    pub(crate) fn follow_activity(&self, activity: crate::sync::cadence::Activity) {
        let _ = self.activity.send(activity);
    }

    /// Starts the account's worker, or wakes it for one more round.
    pub(crate) fn start(&self, account_id: &str) {
        let Ok(retired) = self.retired.lock() else {
            return;
        };
        if retired.contains(account_id) {
            return;
        }
        let Ok(mut workers) = self.workers.lock() else {
            return;
        };
        if let Some(worker) = workers.get(account_id)
            && !worker.task.is_finished()
        {
            worker.wake.notify_one();
            return;
        }
        let Some(service) = self.service.upgrade() else {
            return;
        };
        let wake = Arc::new(Notify::new());
        wake.notify_one();
        let task = self.runtime.spawn(run(
            service,
            account_id.to_owned(),
            wake.clone(),
            self.activity.subscribe(),
        ));
        workers.insert(account_id.to_owned(), Worker { task, wake });
    }

    /// Starts, or restarts with fresh settings, the account's worker. An old
    /// connection is never reused after the account changes.
    pub(crate) fn restart(&self, account_id: &str) {
        self.retire_now(account_id, false);
        self.start(account_id);
    }

    /// Stops the account's worker without retiring the id, for an account that
    /// changed to a backend this manager does not serve.
    pub(crate) fn stop(&self, account_id: &str) {
        self.retire_now(account_id, false);
    }

    /// Stops the account's worker and keeps it stopped, so a delayed start
    /// after a removal cannot recreate it.
    pub(crate) fn retire(&self, account_id: &str) {
        self.retire_now(account_id, true);
    }

    fn retire_now(&self, account_id: &str, remember: bool) {
        if remember {
            self.retired
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(account_id.to_owned());
        }
        let worker = self
            .workers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(account_id);
        let Some(worker) = worker else {
            return;
        };
        worker.wake.notify_one();
        worker.task.abort();
    }

    /// Stops every worker; the core is closing. Returns the stopped tasks so
    /// the caller can wait for them to finish.
    pub(crate) fn shutdown(&self) -> Vec<tokio::task::AbortHandle> {
        let mut stopped = Vec::new();
        let workers: Vec<Worker> = self
            .workers
            .lock()
            .map(|mut workers| workers.drain().map(|(_, worker)| worker).collect())
            .unwrap_or_default();
        for worker in workers {
            worker.task.abort();
            stopped.push(worker.task.abort_handle());
        }
        stopped
    }

    #[cfg(test)]
    pub(crate) fn has_worker(&self, account_id: &str) -> bool {
        self.workers
            .lock()
            .map(|workers| workers.contains_key(account_id))
            .unwrap_or(false)
    }
}

impl Drop for Pop3Manager {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

enum Round {
    Synced,
    Retry,
    Stop,
}

async fn run(
    service: Arc<Mutex<AccountService>>,
    account_id: String,
    wake: Arc<Notify>,
    mut activity: tokio::sync::watch::Receiver<crate::sync::cadence::Activity>,
) {
    let mut failures = 0u32;
    loop {
        let outcome = round(&service, &account_id).await;
        let wait = match outcome {
            Round::Synced => {
                failures = 0;
                if *activity.borrow_and_update() == crate::sync::cadence::Activity::Background {
                    BACKGROUND_INTERVAL
                } else {
                    ACTIVE_INTERVAL
                }
            }
            Round::Retry => {
                failures = failures.saturating_add(1);
                backoff(failures)
            }
            // Removed, edited to another backend, or credentials refused:
            // waiting cannot help, and the manager restarts a changed account.
            Round::Stop => return,
        };
        let timer = sleep(wait);
        tokio::pin!(timer);
        tokio::select! {
            () = &mut timer => {}
            () = wake.notified() => {}
            // Coming to the front should not wait out a long background pause.
            changed = activity.changed() => {
                if changed.is_ok()
                    && *activity.borrow_and_update() == crate::sync::cadence::Activity::Active
                {
                    continue;
                }
            }
        }
    }
}

async fn round(service: &Arc<Mutex<AccountService>>, account_id: &str) -> Round {
    let plan = {
        let service = lock_service(service);
        match service.account_backend(account_id) {
            Ok(MailBackend::Pop3) => {}
            Ok(_) | Err(_) => return Round::Stop,
        }
        match service.pop3_plan(account_id) {
            Ok(Some(plan)) => plan,
            Ok(None) => return Round::Stop,
            Err(PlanError::CredentialUntrusted | PlanError::CredentialMissing) => {
                return Round::Stop;
            }
            Err(PlanError::Account(error)) if error.code == crate::ErrorCode::NotFound => {
                return Round::Stop;
            }
            Err(PlanError::Account(_)) => return Round::Retry,
        }
    };

    let (session, capabilities) = match pop3::connect(&plan.route, &plan.login).await {
        Ok(connected) => connected,
        Err(Pop3Error::Authentication | Pop3Error::CredentialMissing) => return Round::Stop,
        Err(_) => return Round::Retry,
    };

    // A server without CAPA leaves both flags unknown; a server that answers
    // CAPA without UIDL records `0`, which the storage layer uses to reset the
    // server-delete policy in the same statement.
    let has = |name: &str| {
        capabilities.as_ref().map(|list| {
            list.iter()
                .any(|capability| capability.eq_ignore_ascii_case(name))
        })
    };
    let recorded = {
        let service = lock_service(service);
        service.record_pop3_capabilities(
            account_id,
            Pop3ServerCapabilities {
                supports_uidl: has("UIDL"),
                supports_top: has("TOP"),
            },
        )
    };
    session.quit().await;
    match recorded {
        Ok(()) => Round::Synced,
        Err(error) => {
            let _ = error;
            Round::Retry
        }
    }
}

fn backoff(failures: u32) -> Duration {
    Duration::from_secs(1u64 << failures.min(8)).min(MAX_BACKOFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_is_bounded() {
        assert!(backoff(0) <= Duration::from_secs(1));
        assert!(backoff(2) <= Duration::from_secs(4));
        assert!(backoff(20) <= MAX_BACKOFF);
    }
}
