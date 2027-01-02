//! A bounded input exists while the core opens. Only a published runtime may
//! consume it. All state except grants and audit records dies with this runtime.
pub(crate) mod channels;
mod display;
mod limits;
mod policy;
pub(crate) mod push_wire;
mod scheduler;
#[cfg(test)]
mod tests;
mod transport;
mod verification;

use mailx_core::{
    CoreEvent, MailStateChangeKind, MailxCore, NewMail, NewMailEvidence, SettingsStore,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    sync::{Notify, mpsc, oneshot},
    task::JoinHandle,
};

use crate::auth::web_push::{PushGrant, VerificationMode};
use crate::auth::{
    AuthStore, ValidatedSession,
    notifications::{MAX_TARGETS, Source},
};
pub(crate) use display::{CopyPreparation, Routes};
use display::{Display, Registry};
use policy::{Arrival, CaptureError, Policy};

fn recheck(core: &MailxCore, source: &Source, ids: &mut Vec<String>) -> bool {
    if !source.current(core) {
        return false;
    }
    let Ok(unread) = core.unread_inbox_email_ids(ids) else {
        return false;
    };
    ids.retain(|id| unread.contains(id));
    !ids.is_empty()
}
use scheduler::{Dispatch, Sample, Target};

pub(crate) const MAX_MESSAGES: usize = 500;
const INPUT_CAPACITY: usize = 64;

#[derive(Clone, Copy, Default)]
struct Status {
    revision: u32,
    last: Option<&'static str>,
    dropped: u64,
}

pub(crate) struct Notifications {
    auth: Arc<AuthStore>,
    settings: Arc<SettingsStore>,
    policy: Mutex<Policy>,
    settings_writes: Mutex<()>,
    registry: Mutex<Registry>,
    status: Mutex<HashMap<String, Status>>,
    tx: mpsc::Sender<Dispatch>,
    rx: Mutex<Option<mpsc::Receiver<Dispatch>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    shutdown: Notify,
    stopped: AtomicBool,
}

impl Notifications {
    pub fn new(auth: Arc<AuthStore>, settings: Arc<SettingsStore>) -> Arc<Self> {
        let (tx, rx) = mpsc::channel(INPUT_CAPACITY);
        Arc::new(Self {
            auth,
            settings,
            policy: Mutex::default(),
            settings_writes: Mutex::default(),
            registry: Mutex::default(),
            status: Mutex::default(),
            tx,
            rx: Mutex::new(Some(rx)),
            worker: Mutex::default(),
            shutdown: Notify::new(),
            stopped: AtomicBool::new(false),
        })
    }

    pub fn start(self: &Arc<Self>, core: &MailxCore) {
        let mut worker = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        if let Some(rx) = self.rx.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let verifier = Arc::new(core.clone());
            let network = core.clone();
            let core = core.clone();
            let recheck = move |source: &Source, ids: &mut Vec<String>| recheck(&core, source, ids);
            let handle = tokio::spawn(scheduler::run(
                self.clone(),
                Box::new(recheck),
                rx,
                Arc::new(move || transport::open(&network)),
                verifier,
            ));
            *worker = Some(handle);
        }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.shutdown.notify_one();
    }

    /// Do not leave the dispatcher holding the instance lock after shutdown.
    pub async fn drain(&self) -> bool {
        self.stop();
        let worker = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        match worker {
            Some(handle) => handle.await.is_ok(),
            None => true,
        }
    }

    /// Record each committed change so a mute followed by an unmute stays visible.
    pub fn settings_changed(&self) {
        self.snapshot();
    }

    // Keep the revocation and the next settings write ordered on a blocking
    // thread. If SQLite fails after saving the preference, the next update
    // must finish the revocation before it can enable previews again.
    pub(crate) fn write_settings<T>(
        &self,
        store: &SettingsStore,
        op: impl FnOnce(&SettingsStore) -> Result<T, mailx_core::AppError>,
    ) -> Result<T, mailx_core::AppError> {
        let _guard = self
            .settings_writes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let clear_if_hidden = || -> Result<(), mailx_core::AppError> {
            if !store.get()?.settings.notifications.show_preview {
                self.auth.revoke_push_hints().map_err(|_| {
                    mailx_core::AppError::new(mailx_core::ErrorCode::StorageUnavailable)
                })?;
            }
            Ok(())
        };
        clear_if_hidden()?;
        let result = op(store)?;
        // The patch has committed. Return it so the host still applies every
        // security side effect, sync marker and settings broadcast. Hidden
        // previews block reads now; the preflight above and startup both retry.
        if clear_if_hidden().is_err() {
            eprintln!("[mailx-server:notifications] verification grant cleanup pending");
        }
        Ok(result)
    }

    fn preview_allowed(&self, arrival: &Arrival) -> bool {
        self.policy
            .lock()
            .is_ok_and(|policy| policy.preview_allowed(arrival))
    }

    fn snapshot(&self) -> Option<policy::Snapshot> {
        // Read under the policy lock. A newer revision published in between would
        // otherwise make this one stale and lose the arrival.
        let mut policy = self.policy.lock().ok()?;
        let (revision, prefs) = self.settings.notification_settings();
        policy.publish(revision, prefs);
        policy.snapshot(revision)
    }

    fn retain_eligible(&self, arrival: &Arrival, ids: &mut Vec<String>) -> bool {
        // Keep the shared lock limited to the bounded in-memory history. Filtering a
        // previous batch must neither block capture nor discard the next arrival.
        let changes = {
            let Ok(mut policy) = self.policy.lock() else {
                return false;
            };
            let (revision, preferences) = self.settings.notification_settings();
            policy.publish(revision, preferences);
            policy.changes_since(arrival)
        };
        changes.is_some_and(|changes| arrival.retain_eligible(&changes, ids))
    }

    pub fn invalidate(&self, account: &str) {
        if let Ok(mut policy) = self.policy.lock() {
            policy.invalidate(account);
        }
    }

    pub fn observe(&self, event: &CoreEvent) {
        match event {
            CoreEvent::MailStateChanged(change)
                if matches!(
                    change.kind,
                    MailStateChangeKind::SenderRule
                        | MailStateChangeKind::Rules
                        | MailStateChangeKind::Categories
                ) =>
            {
                if change.account_ids.is_empty() {
                    self.invalidate("");
                }
                for id in &change.account_ids {
                    self.invalidate(id);
                }
            }
            CoreEvent::AccountRemoved(removed) => self.invalidate(&removed.account_id),
            CoreEvent::E2eeSync(change)
                if change.applied_records > 0 || change.settings_revision.is_some() =>
            {
                self.snapshot();
            }
            _ => {}
        }
    }

    pub fn receive(&self, mail: &NewMail, evidence: NewMailEvidence<'_>) -> Routes {
        self.route(mail, evidence.mailbox_source_id, |id| {
            evidence.is_verified(id)
        })
    }

    fn route(
        &self,
        mail: &NewMail,
        mailbox_source_id: &str,
        verified: impl Fn(&str) -> bool,
    ) -> Routes {
        if self.stopped.load(Ordering::Acquire) {
            return Routes::silent();
        }
        let source = Source {
            account_id: mail.account_id.clone(),
            mailbox_source_id: mailbox_source_id.to_owned(),
        };
        let mut targets: Vec<_> = self
            .auth
            .notification_grants()
            .unwrap_or_default()
            .iter()
            .filter(|grant| grant.sources.contains(&source))
            .map(|grant| Target::external(grant.id.clone(), grant.revision))
            .collect();
        let pushes = self.auth.push_grants();
        let covered = pushes.as_ref().is_some_and(|g| {
            g.iter().any(|p| {
                p.sources.iter().any(|s| {
                    s.account_id == source.account_id
                        && s.mailbox_source_id == source.mailbox_source_id
                })
            })
        });
        let mut routes =
            pushes.map_or_else(Routes::silent, |grants| Routes::new(source.clone(), grants));
        if targets.is_empty() && !covered {
            return routes;
        }
        let permit = self.tx.try_reserve().ok();
        let Some(snapshot) = self.snapshot() else {
            return routes;
        };
        match (Arrival::capture(mail, source, snapshot, verified), permit) {
            (Err(CaptureError::Ineligible), _) => return routes,
            (Err(CaptureError::OverBudget), _) => {}
            (Ok(mut arrival), Some(permit)) => {
                if covered && let Ok(mut registry) = self.registry.lock() {
                    routes.allocate(&mut registry, &arrival, None, &mut targets);
                }
                if targets.iter().any(|t| {
                    t.browser
                        .as_ref()
                        .is_some_and(|d| d.mode != VerificationMode::Off)
                }) {
                    arrival.select_candidates(mail);
                }
                if !targets.is_empty() {
                    permit.send(Dispatch::Incoming(arrival, targets));
                }
                return routes;
            }
            (Ok(arrival), None) => {
                if covered && let Ok(mut registry) = self.registry.lock() {
                    let arrival = Arc::new(arrival);
                    routes.allocate(&mut registry, &arrival, Some(arrival.clone()), &mut targets);
                }
            }
        }
        for target in targets {
            self.report(&target, None);
        }
        routes
    }

    pub async fn test(&self, id: String, revision: u32, session: ValidatedSession) -> &'static str {
        self.sample(Target::external(id, revision), session).await
    }

    pub async fn test_push(&self, grant: PushGrant, session: ValidatedSession) -> &'static str {
        let display = Display::new(
            &grant,
            false,
            VerificationMode::Off,
            tokio::time::Instant::now(),
        );
        self.sample(Target::push(display), session).await
    }

    async fn sample(&self, target: Target, session: ValidatedSession) -> &'static str {
        let (reply, rx) = oneshot::channel();
        let sample = Sample { session, reply };
        if self
            .tx
            .try_send(Dispatch::Sample(target, Box::new(sample)))
            .is_err()
        {
            return "rateLimited";
        }
        tokio::time::timeout(std::time::Duration::from_secs(25), rx)
            .await
            .map_or("unknown", |result| result.unwrap_or("cancelled"))
    }

    fn report(&self, target: &Target, result: Option<&'static str>) {
        if target.browser.is_some() {
            return;
        }
        // A simultaneous settings refresh must not discard a delivery result or drop.
        let Ok(mut statuses) = self.status.lock() else {
            return;
        };
        if statuses.len() >= MAX_TARGETS
            && !statuses.contains_key(&target.id)
            && let Some(first) = statuses.keys().next().cloned()
        {
            statuses.remove(&first);
        }
        let entry = statuses.entry(target.id.clone()).or_default();
        if target.revision < entry.revision {
            return;
        }
        if target.revision != entry.revision {
            *entry = Status {
                revision: target.revision,
                ..Status::default()
            };
        }
        if result.is_some() {
            entry.last = result;
        } else {
            entry.dropped = entry.dropped.saturating_add(1);
        }
    }

    pub fn include_status(&self, targets: &mut [Value]) {
        for target in targets {
            let Some(id) = target["id"].as_str() else {
                continue;
            };
            let status = self.status.lock().ok().and_then(|map| map.get(id).copied());
            if let Some(status) = status
                && target["revision"] == status.revision
            {
                target["lastResult"] = json!(status.last);
                target["dropped"] = json!(status.dropped);
            }
        }
    }
}
