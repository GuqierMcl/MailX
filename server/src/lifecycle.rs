//! The process owns the only mailbox runtime. Browser requests only observe it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use mailx_core::{AppError, ErrorCode, StartupStatus};
use tokio::task::JoinHandle;

use crate::auth::AuthStore;
use crate::instance::{mark_mailbox_initialized, validate_mailbox};
use crate::instance_runtime::InstanceRuntime;
use crate::secret_store::EncryptedVaultStore;

type PendingRuntime = JoinHandle<Option<Arc<InstanceRuntime>>>;
type Shutdown = Shared<BoxFuture<'static, bool>>;

enum Phase {
    AwaitingOwner,
    Opening(PendingRuntime),
    Ready(Arc<InstanceRuntime>),
    Failed(AppError),
    Stopping(Shutdown),
}

struct State {
    phase: Phase,
    revision: u32,
}

pub(crate) struct Lifecycle {
    pub(crate) mail_dir: PathBuf,
    vault: Arc<EncryptedVaultStore>,
    state: Mutex<State>,
}

impl Lifecycle {
    pub(crate) fn new(mail_dir: PathBuf, vault: Arc<EncryptedVaultStore>) -> Arc<Self> {
        Arc::new(Self {
            mail_dir,
            vault,
            state: Mutex::new(State {
                phase: Phase::AwaitingOwner,
                revision: 0,
            }),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn ready(&self) -> Option<Arc<InstanceRuntime>> {
        match &self.state().phase {
            Phase::Ready(runtime) => Some(Arc::clone(runtime)),
            _ => None,
        }
    }

    pub(crate) fn readiness(&self) -> Option<&'static str> {
        match self.state().phase {
            Phase::AwaitingOwner => Some("setup_required"),
            Phase::Ready(_) => Some("ready"),
            _ => None,
        }
    }

    pub(crate) fn status(&self) -> StartupStatus {
        let state = self.state();
        let revision = state.revision;
        match &state.phase {
            Phase::Ready(_) => StartupStatus::Ready { revision },
            Phase::Failed(error) => StartupStatus::Failed {
                revision,
                error: error.clone(),
                can_retry: true,
            },
            Phase::Stopping(_) => StartupStatus::Failed {
                revision,
                error: AppError::new(ErrorCode::CoreNotReady),
                can_retry: false,
            },
            Phase::AwaitingOwner | Phase::Opening(_) => StartupStatus::Initializing {
                revision,
                migration: None,
            },
        }
    }

    pub(crate) fn owner_registered(self: &Arc<Self>, auth: &Arc<AuthStore>) {
        let mut state = self.state();
        if matches!(state.phase, Phase::AwaitingOwner) {
            self.start(&mut state, auth);
        }
    }

    pub(crate) fn retry(self: &Arc<Self>, auth: &Arc<AuthStore>) {
        let mut state = self.state();
        if matches!(state.phase, Phase::Failed(_)) {
            self.start(&mut state, auth);
        }
    }

    fn open(&self, auth: &AuthStore) -> Result<Arc<InstanceRuntime>, AppError> {
        validate_mailbox(&self.mail_dir, &self.vault, auth).map_err(|error| {
            eprintln!("[mailx-server] mailbox validation failed: {error}");
            AppError::new(ErrorCode::StorageUnavailable)
        })?;
        let runtime = InstanceRuntime::open(&self.mail_dir, auth.instance_id, self.vault.clone())?;
        if let Err(error) = mark_mailbox_initialized(auth) {
            eprintln!("[mailx-server] recording mailbox initialization failed: {error}");
            // Sending is still paused and no client has seen this runtime.
            tokio::runtime::Handle::current().block_on(runtime.finish_shutdown());
            return Err(AppError::new(ErrorCode::StorageUnavailable));
        }
        Ok(runtime)
    }

    // Publish the opening task under the same lock as the state transition. Neither a
    // duplicate retry nor a cancelled registration request can create another core.
    fn start(self: &Arc<Self>, state: &mut State, auth: &Arc<AuthStore>) {
        let auth = Arc::clone(auth);
        let lifecycle = Arc::clone(self);
        let opener = Arc::clone(self);
        state.revision += 1;
        state.phase = Phase::Opening(tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || opener.open(&auth))
                .await
                .unwrap_or_else(|_| Err(AppError::new(ErrorCode::Internal)));
            lifecycle.publish(result)
        }));
    }

    fn publish(
        &self,
        result: Result<Arc<InstanceRuntime>, AppError>,
    ) -> Option<Arc<InstanceRuntime>> {
        let mut state = self.state();
        if matches!(state.phase, Phase::Stopping(_)) {
            // The core opened with sending paused. Hand it directly to
            // the drain, without ever publishing it to callers.
            return result.ok();
        }
        state.phase = match result {
            Ok(runtime) => {
                // Publication and shutdown share this lock. An opening that lost
                // the race above must never claim a queued SMTP delivery.
                runtime.core.cancel_shutdown();
                runtime.start_backups();
                Phase::Ready(runtime)
            }
            Err(error) => {
                eprintln!("[mailx-server] mailbox startup failed: {:?}", error.code);
                Phase::Failed(error)
            }
        };
        state.revision += 1;
        None
    }

    pub(crate) fn begin_shutdown(&self) {
        let mut state = self.state();
        if matches!(state.phase, Phase::Stopping(_)) {
            return;
        }
        if let Phase::Ready(runtime) = &state.phase {
            // Publish the pause before clients can observe shutdown, even when
            // every blocking thread is occupied by earlier storage work.
            runtime.stop_backups();
            runtime.core.begin_shutdown();
            runtime.close_clients();
        }
        let previous = std::mem::replace(&mut state.phase, Phase::AwaitingOwner);
        state.revision += 1;
        // HTTP drains before the final worker teardown. A cancelled waiter
        // must leave the same pending task and result for the next waiter.
        state.phase = Phase::Stopping(Self::drain(previous).boxed().shared());
    }

    pub(crate) async fn shutdown(&self) -> bool {
        self.begin_shutdown();
        let drain = match &self.state().phase {
            Phase::Stopping(drain) => drain.clone(),
            _ => unreachable!("shutdown is terminal"),
        };
        drain.await
    }

    async fn drain(previous: Phase) -> bool {
        let runtime = match previous {
            Phase::Ready(runtime) => runtime,
            Phase::Opening(opening) => match opening.await {
                Ok(Some(runtime)) => runtime,
                Ok(None) => return true,
                Err(_) => {
                    eprintln!("[mailx-server] mailbox startup task failed during shutdown");
                    return false;
                }
            },
            _ => return true,
        };
        let drained = runtime.finish_shutdown().await;
        // Core's destructor waits synchronously for cancelled tasks. Even a
        // single-worker executor must be free to run those tasks to completion.
        if tokio::task::spawn_blocking(move || drop(runtime))
            .await
            .is_err()
        {
            eprintln!("[mailx-server] mailbox runtime release failed");
            return false;
        }
        drained
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::ServerConfig, state::AppState};
    use std::sync::mpsc;
    use std::thread;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mail_backup_executor_only_runs_once_after_successful_publication() {
        for shutdown_first in [true, false] {
            let data = crate::test_support::instance_dir();
            let config = ServerConfig::from_lookup(|name| {
                (name == "MAILX_DATA_DIR").then(|| data.path().to_string_lossy().into_owned())
            })
            .unwrap();
            let state = AppState::new(config).unwrap();
            let lifecycle = &state.lifecycle;
            assert!(
                lifecycle
                    .publish(Err(AppError::new(ErrorCode::StorageUnavailable)))
                    .is_none()
            );
            assert!(lifecycle.ready().is_none());
            let opening = lifecycle.clone();
            let instance = state
                .run_auth(move |auth| {
                    auth.test_owner();
                    Ok(opening.open(auth))
                })
                .await
                .unwrap()
                .unwrap();
            assert!(instance.backup_task().is_none());
            if shutdown_first {
                lifecycle.begin_shutdown();
                let late = lifecycle.publish(Ok(instance)).unwrap();
                assert!(late.backup_task().is_none());
                assert!(lifecycle.ready().is_none());
                assert!(Lifecycle::drain(Phase::Ready(late)).await);
            } else {
                assert!(lifecycle.publish(Ok(instance.clone())).is_none());
                let task = instance.backup_task().unwrap();
                instance.start_backups();
                assert_eq!(instance.backup_task(), Some(task));
                lifecycle.begin_shutdown();
                drop(instance);
            }
            assert!(state.shutdown().await);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn shutdown_releases_the_runtime_off_the_only_async_worker() {
        struct DropThread(mpsc::Sender<thread::ThreadId>);

        impl Drop for DropThread {
            fn drop(&mut self) {
                let _ = self.0.send(thread::current().id());
            }
        }

        let data = crate::test_support::instance_dir();
        let config = ServerConfig::from_lookup(|name| {
            (name == "MAILX_DATA_DIR").then(|| data.path().to_string_lossy().into_owned())
        })
        .unwrap();
        let state = AppState::new(config).unwrap();
        state.test_owner().await;
        let (dropped, observed) = mpsc::channel();
        {
            let mut lifecycle = state.lifecycle.state();
            let Phase::Ready(runtime) = &mut lifecycle.phase else {
                panic!("expected a ready mailbox");
            };
            // Tools owns a core clone. Observe its destruction without retaining
            // another runtime reference or inferring the thread from elapsed time.
            let runtime = Arc::get_mut(runtime).unwrap();
            let probe = DropThread(dropped);
            runtime.tools = Arc::new(mailx_core::tools::Tools::new(
                runtime.core.clone(),
                move || {
                    let _ = &probe;
                    String::new()
                },
            ));
        }
        let worker = tokio::spawn(async move {
            assert!(state.shutdown().await);
            thread::current().id()
        })
        .await
        .unwrap();
        assert_ne!(
            observed
                .try_recv()
                .expect("runtime released before shutdown returned"),
            worker
        );
    }
}
