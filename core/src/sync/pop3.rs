//! The serial POP3 worker.
//!
//! One account owns one task and one session at a time. A round opens a
//! connection, reads CAPA, lists the maildrop, stores what is new, reconciles
//! the ledger with what the server still lists, and closes the connection. It
//! never opens a second connection and never goes through `SyncManager`, so no
//! IMAP command, IDLE watcher or on-demand body download can reach a POP3
//! endpoint.
//!
//! The round is split deliberately from the protocol client: the client owns
//! the socket and its timeouts, this module owns what a round means, and the
//! storage layer owns what is durable. The service lock is only ever held for
//! one complete unit of work, never across a network call.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use chrono::Utc;
use tokio::{sync::Notify, task::JoinHandle};
use uuid::Uuid;

use super::diagnostics::{AnnouncedMail, StoredMail, folder_alias, log_new_mail};
use crate::{
    accounts::{AccountService, backend::MailBackend, lock_service, pop3::Pop3State},
    diagnostics::DiagnosticBackend,
    events::{CoreEvent, Events, NewMailMessage},
    mail::{BodyFailureCode, MailAddress, render},
    pop3::{self, Pop3Error, Session, identity},
    storage::{
        pop3::{Pop3LedgerRow, Pop3LedgerState, Pop3MessageStore, Pop3ServerCapabilities},
        sequenced::{SequencedBody, SequencedMessage},
    },
    sync::headers::MessageRecord,
};

/// Minimum periodic wait between POP3 rounds. POP3 opens a fresh login and
/// lists the maildrop on every round, so the 30-second preset floors at 60 s
/// to avoid tripping legacy server rate limits.
const POP3_MIN_INTERVAL: Duration = Duration::from_secs(60);
/// Cooldown between host network-online recovery wakes.
const ONLINE_RECOVERY_COOLDOWN: Duration = Duration::from_secs(3);
/// Retry delay after a transient failure.
const MAX_BACKOFF: Duration = Duration::from_secs(5 * 60);
/// Tombstones older than this are dropped from the ledger.
const TOMBSTONE_RETENTION_DAYS: i64 = 90;

struct Worker {
    task: JoinHandle<()>,
    wake: Arc<Notify>,
    manual_refresh: Arc<std::sync::atomic::AtomicBool>,
}

/// Owns every POP3 account's worker. Separate from `SyncManager`, which never
/// sees a POP3 account.
pub(crate) struct Pop3Manager {
    service: Weak<Mutex<AccountService>>,
    runtime: tokio::runtime::Handle,
    events: Events,
    retired: Mutex<HashSet<String>>,
    workers: Mutex<HashMap<String, Worker>>,
    activity: tokio::sync::watch::Sender<crate::sync::cadence::Activity>,
    global_sync_interval: Arc<Mutex<crate::settings::SyncInterval>>,
    config_rev: tokio::sync::watch::Sender<u64>,
    last_online_wake: Mutex<Option<tokio::time::Instant>>,
}

impl Pop3Manager {
    pub(crate) fn new(
        service: &Arc<Mutex<AccountService>>,
        runtime: tokio::runtime::Handle,
        events: Events,
    ) -> Self {
        Self {
            service: Arc::downgrade(service),
            runtime,
            events,
            retired: Mutex::new(HashSet::new()),
            workers: Mutex::new(HashMap::new()),
            activity: tokio::sync::watch::channel(crate::sync::cadence::Activity::default()).0,
            global_sync_interval: Arc::new(Mutex::new(crate::settings::SyncInterval::Minute1)),
            config_rev: tokio::sync::watch::channel(0u64).0,
            last_online_wake: Mutex::new(None),
        }
    }

    /// Reuses the sync manager's idea of whether the app is in front.
    pub(crate) fn follow_activity(&self, activity: crate::sync::cadence::Activity) {
        let _ = self.activity.send(activity);
    }

    pub(crate) fn set_global_sync_interval(&self, interval: crate::settings::SyncInterval) {
        if let Ok(mut guard) = self.global_sync_interval.lock() {
            *guard = interval;
        }
        self.config_rev
            .send_modify(|rev| *rev = rev.saturating_add(1));
    }

    pub(crate) fn on_account_sync_interval_changed(&self) {
        self.config_rev
            .send_modify(|rev| *rev = rev.saturating_add(1));
    }

    /// Wakes periodic POP3 workers when connectivity returns (throttled to 3 s).
    pub(crate) fn notify_network_online(&self) {
        let now = tokio::time::Instant::now();
        {
            let Ok(mut last) = self.last_online_wake.lock() else {
                return;
            };
            if last
                .is_some_and(|prev| now.saturating_duration_since(prev) < ONLINE_RECOVERY_COOLDOWN)
            {
                return;
            }
            *last = Some(now);
        }
        let Some(service) = self.service.upgrade() else {
            return;
        };
        let candidates: Vec<(String, Arc<Notify>)> = self
            .workers
            .lock()
            .map(|workers| {
                workers
                    .iter()
                    .filter(|(_, worker)| !worker.task.is_finished())
                    .map(|(id, worker)| (id.clone(), worker.wake.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for (id, wake) in candidates {
            if !effective_pop3_interval(&service, &id, &self.global_sync_interval).is_manual() {
                wake.notify_one();
            }
        }
    }

    /// Starts the account's worker, or wakes it for one more round.
    pub(crate) fn start(&self, account_id: &str) {
        self.start_inner(account_id, false);
    }

    /// Explicitly refreshes a POP3 account now, even when configured for Manual sync.
    pub(crate) fn refresh(&self, account_id: &str) {
        self.start_inner(account_id, true);
    }

    fn start_inner(&self, account_id: &str, explicit_refresh: bool) {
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
            if explicit_refresh {
                worker
                    .manual_refresh
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            worker.wake.notify_one();
            return;
        }
        let Some(service) = self.service.upgrade() else {
            return;
        };
        let wake = Arc::new(Notify::new());
        let manual_refresh = Arc::new(std::sync::atomic::AtomicBool::new(explicit_refresh));
        let is_manual =
            effective_pop3_interval(&service, account_id, &self.global_sync_interval).is_manual();
        if explicit_refresh || !is_manual {
            wake.notify_one();
        }
        let task = self.runtime.spawn(run(
            service,
            account_id.to_owned(),
            wake.clone(),
            manual_refresh.clone(),
            self.activity.subscribe(),
            self.global_sync_interval.clone(),
            self.config_rev.subscribe(),
            self.events.clone(),
        ));
        workers.insert(
            account_id.to_owned(),
            Worker {
                task,
                wake,
                manual_refresh,
            },
        );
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

fn effective_pop3_interval(
    service: &Arc<Mutex<AccountService>>,
    account_id: &str,
    global: &Mutex<crate::settings::SyncInterval>,
) -> crate::settings::SyncInterval {
    let fallback = global
        .lock()
        .map_or(crate::settings::SyncInterval::Minute1, |guard| *guard);
    lock_service(service)
        .sync_identity(account_id)
        .ok()
        .and_then(|identity| identity.sync_interval)
        .unwrap_or(fallback)
}

#[allow(clippy::too_many_arguments)]
async fn run(
    service: Arc<Mutex<AccountService>>,
    account_id: String,
    wake: Arc<Notify>,
    manual_refresh: Arc<std::sync::atomic::AtomicBool>,
    mut activity: tokio::sync::watch::Receiver<crate::sync::cadence::Activity>,
    global_sync_interval: Arc<Mutex<crate::settings::SyncInterval>>,
    mut config_rev: tokio::sync::watch::Receiver<u64>,
    events: Events,
) {
    let mut failures = 0u32;
    loop {
        let forced = manual_refresh.swap(false, std::sync::atomic::Ordering::AcqRel);
        let interval = effective_pop3_interval(&service, &account_id, &global_sync_interval);
        let skip_network = interval.is_manual() && !forced;
        let retry_wait = if skip_network {
            // Still drain due local deletions offline without logging into POP3.
            let deleted_result = drain_local_deletions(&service, &account_id).await;
            if let Err(error) = deleted_result
                && error.code == crate::ErrorCode::NotFound
            {
                return;
            }
            None
        } else {
            match round(&service, &account_id, &events).await {
                Round::Synced => {
                    failures = 0;
                    None
                }
                Round::Retry => {
                    failures = failures.saturating_add(1);
                    Some(backoff(failures))
                }
                // Removed, edited to another backend, or credentials refused:
                // waiting cannot help, and the manager restarts a changed account.
                Round::Stop => return,
            }
        };
        let ended = tokio::time::Instant::now();
        let mut config_open = true;
        let mut was_manual = interval.is_manual();
        loop {
            let _ = *config_rev.borrow_and_update();
            let interval = effective_pop3_interval(&service, &account_id, &global_sync_interval);
            if was_manual && !interval.is_manual() {
                break;
            }
            was_manual = interval.is_manual();
            let periodic = match retry_wait {
                Some(_) if interval.is_manual() => None,
                Some(wait) => Some(wait),
                None => interval.poll_duration().map(|d| d.max(POP3_MIN_INTERVAL)),
            };
            // A user deletion is due in seconds; it must not wait out a full
            // polling interval (and still runs on time in Manual mode).
            let del_wait = deletion_wait(&service, &account_id);
            let wait = match (periodic, del_wait) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let current_activity = *activity.borrow_and_update();
            tokio::select! {
                () = async {
                    match wait {
                        Some(duration) => tokio::time::sleep_until(ended + duration).await,
                        None => std::future::pending::<()>().await,
                    }
                } => break,
                () = wake.notified() => break,
                changed = config_rev.changed(), if config_open => {
                    config_open = changed.is_ok();
                }
                // Coming to the front wakes periodic POP3 workers (never Manual).
                changed = activity.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    if current_activity != crate::sync::cadence::Activity::Active
                        && *activity.borrow_and_update() == crate::sync::cadence::Activity::Active
                        && !effective_pop3_interval(&service, &account_id, &global_sync_interval)
                            .is_manual()
                    {
                        tokio::select! {
                            () = tokio::time::sleep_until(ended + crate::sync::cadence::FRONT_WAKE_MIN_GAP) => {}
                            () = wake.notified() => {}
                        }
                        break;
                    }
                }
            }
        }
    }
}

// File verification can cover a multi-account save. Do it outside both the
// async worker and the service mutex, then recheck the backend under lock.
async fn drain_local_deletions(
    service: &Arc<Mutex<AccountService>>,
    account_id: &str,
) -> Result<(), crate::error::AppError> {
    let id = account_id.to_owned();
    let service = service.clone();
    tokio::task::spawn_blocking(move || {
        let now = Utc::now();
        let files = lock_service(&service).storage().due_files(&id, now)?;
        let verified = files.verify()?;
        let mut guard = lock_service(&service);
        if guard.account_backend(&id)? != MailBackend::Pop3 {
            return Err(crate::error::AppError::new(crate::ErrorCode::NotFound));
        }
        guard
            .storage_mut()
            .execute_local_deletions_verified(&id, now, &verified)?;
        Ok(())
    })
    .await
    .map_err(|_| crate::error::AppError::new(crate::ErrorCode::Internal))?
}

/// One complete round. The connection is closed before returning, whatever
/// the outcome, so an account never holds its maildrop across a wait.
async fn round(service: &Arc<Mutex<AccountService>>, account_id: &str, events: &Events) -> Round {
    // Deleting locally is device work, not server work: it runs before the
    // connection so a due deletion lands even when the server cannot be
    // reached, and on the undo window's clock rather than the poll's.
    match drain_local_deletions(service, account_id).await {
        Ok(_) => {}
        Err(error) if error.code == crate::ErrorCode::NotFound => return Round::Stop,
        Err(_) => return Round::Retry,
    }
    let plan = {
        let service = lock_service(service);
        match service.account_backend(account_id) {
            Ok(MailBackend::Pop3) => {}
            Ok(_) | Err(_) => return Round::Stop,
        }
        match service.pop3_plan(account_id) {
            Ok(Some(plan)) => plan,
            Ok(None) => return Round::Stop,
            Err(error) => {
                return if AccountService::pop3_stopped_by(&error) {
                    Round::Stop
                } else {
                    Round::Retry
                };
            }
        }
    };

    let (session, capabilities) = match pop3::connect(&plan.route, &plan.login).await {
        Ok(connected) => connected,
        Err(Pop3Error::Authentication | Pop3Error::CredentialMissing) => return Round::Stop,
        Err(_) => return Round::Retry,
    };
    match sync_maildrop(service, account_id, session, &capabilities, events).await {
        Ok(outcome) => outcome,
        Err(_) => Round::Retry,
    }
}

/// A message the current session lists, with the identity the account's mode
/// gives it. `header` is filled in when the identity had to be computed from
/// it, or when the body will not be read.
struct Candidate {
    number: u32,
    size: Option<u64>,
    uidl: String,
    header: Option<Vec<u8>>,
}

async fn sync_maildrop(
    service: &Arc<Mutex<AccountService>>,
    account_id: &str,
    mut session: Session,
    capabilities: &Option<Vec<String>>,
    events: &Events,
) -> Result<Round, Pop3Error> {
    let has = |name: &str| {
        capabilities.as_ref().map(|list| {
            list.iter()
                .any(|capability| capability.eq_ignore_ascii_case(name))
        })
    };
    let record_capabilities = |supports_uidl: Option<bool>, supports_top: Option<bool>| {
        let service = service.clone();
        let account_id = account_id.to_owned();
        let capabilities = Pop3ServerCapabilities {
            supports_uidl,
            supports_top,
        };
        let service = lock_service(&service);
        service
            .record_pop3_capabilities(&account_id, capabilities)
            .map_err(|_| Pop3Error::Io)
    };
    record_capabilities(has("UIDL"), has("TOP"))?;

    let Some(mut state) = ({
        let service = lock_service(service);
        service.pop3_state(account_id)
    })
    .map_err(|_| Pop3Error::Io)?
    else {
        let _ = session.quit().await;
        return Ok(Round::Stop);
    };

    // The durable verdict, not this session's CAPA, decides the identity mode.
    // Only a confirmed "no UIDL" switches to fingerprints: an unknown server
    // may still answer the command, and the round tries it below.
    let mut uidl_mode = state.policy.supports_uidl != Some(false);

    // An empty maildrop with nothing in the ledger is the common quiet round:
    // there is nothing to list, nothing to reconcile and nothing to read. It
    // still counts as a complete round, so the one-time history option is
    // settled here rather than waiting for the first message to arrive.
    if session.stat().await? == 0 && state.ledger.is_empty() {
        let quit = session.quit().await;
        if quit.is_err() {
            return Ok(Round::Retry);
        }
        settle_first_sync(service, account_id, &state, events)?;
        return Ok(Round::Synced);
    }

    let listed = session.list().await?;

    let uidl_listing = if uidl_mode {
        session.uidl().await?
    } else {
        None
    };
    let mut candidates = match uidl_listing {
        Some(identities) => candidates_from_uidl(identities, &listed),
        None => {
            if uidl_mode {
                // CAPA promised UIDL and the command refused it. Record the
                // durable verdict — which also resets the delete policy — and
                // read the state again before going on.
                record_capabilities(Some(false), has("TOP"))?;
                uidl_mode = false;
                state = ({
                    let service = lock_service(service);
                    service.pop3_state(account_id)
                })
                .map_err(|_| Pop3Error::Io)?
                .ok_or(Pop3Error::Io)?;
            }
            fingerprint_candidates(&mut session, listed).await?
        }
    };

    let uidl_kind = if uidl_mode { "uidl" } else { "fingerprint" };
    // A message number means something only inside the session that listed it.
    // Deletions are issued from this map and never from a remembered number.
    let (numbers, ambiguous) = session_numbers(&candidates);
    let known: HashSet<&str> = state
        .ledger
        .iter()
        .filter(|row| row.uidl_kind == uidl_kind)
        .map(|row| row.uidl.as_str())
        .collect();
    let mut present: HashSet<String> = candidates.iter().map(|c| c.uidl.clone()).collect();
    let mut fresh: Vec<Candidate> = candidates
        .drain(..)
        .filter(|candidate| !known.contains(candidate.uidl.as_str()))
        .collect();

    // Drift: a server that renumbered its maildrop replaces identities in
    // bulk. Matching them by headers keeps the fetch state and the delete
    // clock instead of downloading the whole mailbox again.
    if !fresh.is_empty() {
        let absent: Vec<Pop3LedgerRow> = state
            .ledger
            .iter()
            .filter(|row| {
                row.uidl_kind == uidl_kind
                    && !present.contains(&row.uidl)
                    && row.deleted_locally_at.is_none()
                    && matches!(
                        row.state,
                        Pop3LedgerState::Seen
                            | Pop3LedgerState::Fetched
                            | Pop3LedgerState::BodySkipped
                            | Pop3LedgerState::DeletePending
                            | Pop3LedgerState::DeleteIssued
                    )
            })
            .cloned()
            .collect();
        // Only a one-for-one replacement is a renumbering; anything else is
        // ordinary churn.
        if !absent.is_empty() && fresh.len() == absent.len() {
            merge_drift(service, &mut session, &absent, &mut fresh, &mut present).await?;
        }
    }

    // Everything the ledger knows and the server no longer lists is either a
    // confirmed deletion or gone for another reason.
    let reconciled = {
        let now = now();
        let mut service = lock_service(service);
        let reconciled = service
            .pop3_reconcile_absences(account_id, &state.source_id, uidl_kind, &present, &now)
            .map_err(|_| Pop3Error::Io)?;
        let cutoff = (Utc::now() - chrono::Duration::days(TOMBSTONE_RETENTION_DAYS)).to_rfc3339();
        let _ = service.pop3_cleanup_tombstones(account_id, &state.source_id, &cutoff);
        reconciled
    };

    let (mut arrivals, stored_ids) =
        fetch(service, account_id, &state, &mut session, uidl_kind, fresh).await?;

    let mut rule_tags_changed = false;
    let mut rule_account_ids: Vec<String> = Vec::new();
    let mut checks = crate::events::NotificationChecks::default();
    if state.policy.initial_sync_completed && !stored_ids.is_empty() {
        let rule_effects = lock_service(service).apply_incoming_rules_to_message_ids(
            account_id,
            &stored_ids,
            Utc::now(),
        );
        if !rule_effects.wake_accounts.is_empty() {
            let _ = drain_local_deletions(service, account_id).await;
        }
        if rule_effects.affected.changed_count > 0 {
            let service = lock_service(service);
            for item in &mut arrivals {
                item.in_main_list = service.is_message_in_main_list(&item.email_id);
            }
        }
        rule_tags_changed = rule_effects.tags_changed;
        rule_account_ids = rule_effects.affected.account_ids;
        checks = rule_effects.notifications;
    }

    // Only after this round's new mail is durably stored: `deleteAfterFetch`
    // may reach the messages just fetched, and nothing may be deleted that
    // this device has not fully stored.
    delete_due(
        service,
        account_id,
        &state,
        &mut session,
        &numbers,
        &ambiguous,
    )
    .await?;

    {
        let now = now();
        let seen: Vec<String> = present.into_iter().collect();
        let mut service = lock_service(service);
        let _ = service.pop3_touch_ledger(account_id, &state.source_id, &seen, &now);
    }

    // With the history option on, this round's first batch is the mailbox's
    // past, not news: it is about to be marked read, so it must not also
    // announce itself as new mail (or flood the notification and badge it is
    // meant to prevent).
    let settling_history =
        !state.policy.initial_sync_completed && state.policy.mark_history_read_on_first_sync;

    let quit = session.quit().await;
    announce(
        service,
        account_id,
        &state,
        StoredMail {
            baseline: settling_history,
            total: stored_ids.len(),
            ..StoredMail::default()
        },
        if settling_history {
            Vec::new()
        } else {
            arrivals
        },
        checks,
        events,
    );
    let state_changed_count = u32::try_from(stored_ids.len())
        .unwrap_or(u32::MAX)
        .saturating_add(reconciled.reverted)
        .saturating_add(reconciled.gone);
    if state_changed_count > 0 && (!settling_history || quit.is_err()) {
        let mut sampled_ids = stored_ids;
        sampled_ids.truncate(500);
        let mut account_ids = vec![account_id.to_owned()];
        for extra in rule_account_ids {
            if !account_ids.contains(&extra) {
                account_ids.push(extra);
            }
        }
        events.emit(&CoreEvent::MailStateChanged(
            crate::events::MailStateChanged {
                account_ids,
                email_ids: sampled_ids,
                source: crate::events::MailChangeSource::User,
                kind: if rule_tags_changed {
                    crate::events::MailStateChangeKind::Tags
                } else {
                    crate::events::MailStateChangeKind::Flags
                },
                changed_count: state_changed_count,
                undo_token: None,
            },
        ));
    }
    if quit.is_err() {
        return Ok(Round::Retry);
    }
    settle_first_sync(service, account_id, &state, events)?;
    Ok(Round::Synced)
}

fn candidates_from_uidl(
    identities: Vec<(u32, String)>,
    listed: &[pop3::ListedMessage],
) -> Vec<Candidate> {
    let sizes: HashMap<u32, Option<u64>> = listed
        .iter()
        .map(|message| (message.number, message.size))
        .collect();
    identities
        .into_iter()
        .map(|(number, uidl)| Candidate {
            number,
            size: sizes.get(&number).copied().flatten(),
            uidl,
            header: None,
        })
        .collect()
}

/// Identities for a server without UIDL: the header block plus the listed
/// size. A server that refuses `TOP` cannot give a header-only view, so its
/// messages are skipped rather than read whole just for their headers.
async fn fingerprint_candidates(
    session: &mut Session,
    listed: Vec<pop3::ListedMessage>,
) -> Result<Vec<Candidate>, Pop3Error> {
    let mut candidates = Vec::with_capacity(listed.len());
    for message in listed {
        let header = match session.top(message.number).await {
            Ok(header) => header,
            Err(Pop3Error::Refused) => continue,
            Err(error) => return Err(error),
        };
        let uidl = identity::sequence_fingerprint(&header, message.size.unwrap_or(0));
        candidates.push(Candidate {
            number: message.number,
            size: message.size,
            uidl,
            header: Some(header),
        });
    }
    Ok(candidates)
}

/// Matches identities that disappeared against identities that appeared, by
/// `(Message-ID, size)`, and gives each match its new UIDL in place. Anything
/// unmatched stays new mail; the ledger rows left over are then treated as
/// gone by the reconciliation that follows.
async fn merge_drift(
    service: &Arc<Mutex<AccountService>>,
    session: &mut Session,
    absent: &[Pop3LedgerRow],
    fresh: &mut Vec<Candidate>,
    present: &mut HashSet<String>,
) -> Result<(), Pop3Error> {
    let mut unmatched: Vec<&Pop3LedgerRow> = absent.iter().collect();
    let mut remaining: Vec<Candidate> = Vec::new();
    for mut candidate in std::mem::take(fresh) {
        if candidate.header.is_none() {
            match session.top(candidate.number).await {
                Ok(header) => candidate.header = Some(header),
                Err(Pop3Error::Refused) => {
                    remaining.push(candidate);
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
        let message_id = candidate
            .header
            .as_deref()
            .map(identity::normalized_message_id)
            .unwrap_or_default();
        let matched = if message_id.is_empty() {
            None
        } else {
            unmatched.iter().position(|row| {
                row.message_id_header
                    .as_deref()
                    .is_some_and(|known| identity::same_message(known, &message_id))
                    && row.size == candidate.size
            })
        };
        let Some(index) = matched else {
            remaining.push(candidate);
            continue;
        };
        let row = unmatched.remove(index);
        let now = now();
        {
            let mut service = lock_service(service);
            service
                .pop3_relabel_uidl(
                    &row.id,
                    &candidate.uidl,
                    candidate.size,
                    Some(&message_id),
                    &now,
                )
                .map_err(|_| Pop3Error::Io)?;
        }
        present.insert(candidate.uidl.clone());
    }
    *fresh = remaining;
    Ok(())
}

/// The identities this session listed, with the message number each one has
/// in this session. An identity two messages claim is ambiguous: nothing is
/// ever deleted by it, because there is no way to be sure which one a `DELE`
/// would reach.
fn session_numbers(candidates: &[Candidate]) -> (HashMap<String, u32>, HashSet<String>) {
    let mut numbers = HashMap::new();
    let mut ambiguous = HashSet::new();
    for candidate in candidates {
        if numbers
            .insert(candidate.uidl.clone(), candidate.number)
            .is_some()
        {
            ambiguous.insert(candidate.uidl.clone());
        }
    }
    (numbers, ambiguous)
}

/// Issues `DELE` for the messages the account's policy, or the user's local
/// deletion, has released. Every number comes from this session's listing.
///
/// `DELE` is only a request: RFC 1939 applies it at `QUIT`. The rows move to
/// `delete_issued`, and the next round's listing — not this reply — decides
/// whether they are gone (confirmed) or were rolled back (still listed). A
/// message whose identity is not listed this session is left alone; the next
/// round tries again rather than guessing a number.
async fn delete_due(
    service: &Arc<Mutex<AccountService>>,
    account_id: &str,
    state: &Pop3State,
    session: &mut Session,
    numbers: &HashMap<String, u32>,
    ambiguous: &HashSet<String>,
) -> Result<(), Pop3Error> {
    let due = {
        let now = now();
        let mut service = lock_service(service);
        service
            .claim_due_pop3_deletions(account_id, &state.source_id, &now)
            .map_err(|_| Pop3Error::Io)?
    };
    let mut issued = Vec::new();
    for deletion in due {
        if ambiguous.contains(&deletion.uidl) {
            continue;
        }
        let Some(number) = numbers.get(&deletion.uidl) else {
            continue;
        };
        match session.delete(*number).await {
            Ok(()) => issued.push(deletion.ledger_id),
            // The server refused this one message. It stays `delete_pending`
            // and is tried again next round.
            Err(Pop3Error::Refused) => continue,
            // A dead session discards every `DELE` it accepted, since none was
            // committed by `QUIT`: record nothing, and the rows stay pending.
            Err(error) => return Err(error),
        }
    }
    if !issued.is_empty() {
        let now = now();
        let mut service = lock_service(service);
        service
            .pop3_mark_delete_issued(&issued, &now)
            .map_err(|_| Pop3Error::Io)?;
    }
    Ok(())
}

/// How long until the account's next scheduled local deletion is due, if one
/// is waiting. Used to shorten the wait between rounds so the undo window
/// lands on time. A deletion already due wakes the worker almost at once.
fn deletion_wait(service: &Arc<Mutex<AccountService>>, account_id: &str) -> Option<Duration> {
    let due = {
        let service = lock_service(service);
        service.next_deletion_due(account_id).ok()??
    };
    let wait = (due - Utc::now())
        .to_std()
        .unwrap_or(Duration::ZERO)
        .max(Duration::from_secs(1));
    Some(wait)
}

/// What rendering one message produced.
enum Prepared {
    Ready(SequencedBody),
    Failed(BodyFailureCode),
}
/// Reads and stores every new message. A failure that belongs to one message
/// never blocks the rest; a failure that belongs to the session ends the
/// round.
async fn fetch(
    service: &Arc<Mutex<AccountService>>,
    account_id: &str,
    state: &Pop3State,
    session: &mut Session,
    uidl_kind: &'static str,
    fresh: Vec<Candidate>,
) -> Result<(Vec<NewMailMessage>, Vec<String>), Pop3Error> {
    let mut arrivals = Vec::new();
    let mut stored_ids = Vec::new();
    for candidate in fresh {
        let too_large = candidate
            .size
            .is_some_and(|size| size > render::MAX_MESSAGE_BYTES as u64);

        // A message over the limit is stored header-only. Its header comes from
        // TOP; a server without TOP gives nothing to store, and the ledger row
        // keeps it from being retried every round.
        let mut header = candidate.header.clone();
        if too_large && header.is_none() {
            header = match session.top(candidate.number).await {
                Ok(header) => Some(header),
                Err(Pop3Error::Refused) => None,
                Err(error) => return Err(error),
            };
        }

        if too_large {
            // The header still belongs in the list: the mail exists, only its
            // body is out of reach. A server that cannot give a header-only
            // view leaves nothing to store, and the ledger row alone keeps the
            // message from being asked for again every round.
            let Some(header) = header else {
                skipped(service, account_id, state, &candidate, uidl_kind, &[])?;
                continue;
            };
            let record = header_record(&header, candidate.size, Utc::now(), &state.host);
            let store = Pop3MessageStore {
                ledger_id: None,
                uidl: candidate.uidl.clone(),
                uidl_kind,
                size: candidate.size,
                message_id_header: record.message_id_header.clone(),
                state: Pop3LedgerState::BodySkipped,
            };
            let message_id = Uuid::new_v4().to_string();
            let message = SequencedMessage {
                message_id: message_id.clone(),
                header: record,
                body: None,
                body_failure: Some(BodyFailureCode::TooLarge),
            };
            let now = now();
            {
                let mut service = lock_service(service);
                service
                    .pop3_store_message(
                        account_id,
                        &state.source_id,
                        &state.folder_id,
                        store,
                        message,
                        &now,
                    )
                    .map_err(|_| Pop3Error::Io)?;
            }
            stored_ids.push(message_id);
            continue;
        }

        let raw = match session.retr(candidate.number, candidate.size).await {
            Ok(raw) => raw,
            // The server refused this one message: leave it for the next round
            // rather than stopping the mailbox.
            Err(Pop3Error::Refused) => continue,
            // A message this client cannot read is recorded so it is not read
            // again; a session failure ends the round.
            Err(error) if !error.is_transient() => {
                let header = header.as_deref().unwrap_or(&[]);
                skipped(service, account_id, state, &candidate, uidl_kind, header)?;
                continue;
            }
            Err(error) => return Err(error),
        };

        let header = header.unwrap_or_else(|| header_block(&raw));
        let message_id = Uuid::new_v4().to_string();
        let prepared = {
            let blobs = state.blobs.clone();
            let rendered_for = message_id.clone();
            let bytes = raw.clone();
            tokio::task::spawn_blocking(move || match render::render(&bytes, &rendered_for) {
                Ok(rendered) => match blobs.put(&bytes) {
                    Ok(blob) => Prepared::Ready(SequencedBody { blob, rendered }),
                    Err(_) => Prepared::Failed(BodyFailureCode::Storage),
                },
                Err(render::RenderError::TooLarge) => Prepared::Failed(BodyFailureCode::TooLarge),
                Err(_) => Prepared::Failed(BodyFailureCode::Parse),
            })
            .await
            .map_err(|_| Pop3Error::Io)?
        };

        let record = header_record(&header, candidate.size, Utc::now(), &state.host);
        let store = Pop3MessageStore {
            ledger_id: None,
            uidl: candidate.uidl.clone(),
            uidl_kind,
            size: candidate.size,
            message_id_header: record.message_id_header.clone(),
            state: Pop3LedgerState::Fetched,
        };
        let message = match prepared {
            Prepared::Ready(body) => SequencedMessage {
                message_id,
                header: record,
                body: Some(body),
                body_failure: None,
            },
            Prepared::Failed(failure) => SequencedMessage {
                message_id,
                header: record,
                body: None,
                body_failure: Some(failure),
            },
        };
        let stored_id = message.message_id.clone();
        let arrival = arrival(&message);
        let now = now();
        {
            let mut service = lock_service(service);
            service
                .pop3_store_message(
                    account_id,
                    &state.source_id,
                    &state.folder_id,
                    store,
                    message,
                    &now,
                )
                .map_err(|_| Pop3Error::Io)?;
        }
        stored_ids.push(stored_id);
        if let Some(arrival) = arrival {
            arrivals.push(arrival);
        }
    }
    Ok((arrivals, stored_ids))
}

/// Records a message the round will not read, so the next round skips it.
fn skipped(
    service: &Arc<Mutex<AccountService>>,
    account_id: &str,
    state: &Pop3State,
    candidate: &Candidate,
    uidl_kind: &'static str,
    header: &[u8],
) -> Result<(), Pop3Error> {
    let message_id_header = identity::normalized_message_id(header);
    let store = Pop3MessageStore {
        ledger_id: None,
        uidl: candidate.uidl.clone(),
        uidl_kind,
        size: candidate.size,
        message_id_header: (!message_id_header.is_empty()).then_some(message_id_header),
        state: Pop3LedgerState::BodySkipped,
    };
    let now = now();
    let mut service = lock_service(service);
    service
        .record_pop3_skipped(account_id, &state.source_id, store, &now)
        .map_err(|_| Pop3Error::Io)
}

/// The header block of a complete message: everything up to the blank line.
fn header_block(raw: &[u8]) -> Vec<u8> {
    match raw.windows(4).position(|window| window == b"\r\n\r\n") {
        Some(index) => raw[..index + 4].to_vec(),
        None => raw.to_vec(),
    }
}

fn header_record(
    header: &[u8],
    size: Option<u64>,
    now: chrono::DateTime<Utc>,
    host: &str,
) -> MessageRecord {
    let remote = crate::imap::RemoteHeader {
        provider_identity: None,
        uid: 0,
        flags: Vec::new(),
        internal_date: None,
        size: size.and_then(|size| u32::try_from(size).ok()),
        header: header.to_vec(),
    };
    crate::sync::headers::parse_header(&remote, now, crate::providers::for_imap_host(host))
}

/// What the notification shows of one arrival. The header is already parsed;
/// nothing here reads the body back.
fn arrival(message: &SequencedMessage) -> Option<NewMailMessage> {
    let from = MailAddress {
        name: message.header.from_name.clone(),
        address: message.header.from_address.clone(),
    };
    if from.address.is_empty() {
        return None;
    }
    let code_cutoff = Utc::now() - chrono::Duration::minutes(15);
    let fresh_code = message.header.is_code_candidate
        && chrono::DateTime::parse_from_rfc3339(&message.header.received_at)
            .is_ok_and(|dt| dt.with_timezone(&Utc) >= code_cutoff);
    Some(NewMailMessage {
        email_id: message.message_id.clone(),
        from,
        subject: message.header.subject.clone(),
        received_at: message.header.received_at.clone(),
        is_priority: false,
        in_main_list: message.header.detected_category.is_personal() || fresh_code,
    })
}

/// Settles the one-time "mark the history read" option at the end of a
/// complete round.
///
/// The option has exactly one chance: the first round that finishes. Everything
/// in the inbox at that point came from the server before the round finished,
/// which is the history the user asked to settle; mail arriving afterwards is
/// later and keeps whatever state the server gave it. The option being off
/// still spends the chance — turning it on later must not touch messages that
/// have since arrived. A storage failure returns before the completion stamp,
/// so the next round tries again instead of losing the choice.
fn settle_first_sync(
    service: &Arc<Mutex<AccountService>>,
    account_id: &str,
    state: &Pop3State,
    events: &Events,
) -> Result<(), Pop3Error> {
    if state.policy.initial_sync_completed {
        return Ok(());
    }
    if state.policy.mark_history_read_on_first_sync {
        let marked = {
            let mut service = lock_service(service);
            service.mark_scope_read(
                &crate::mail::MarkReadScope::Folder {
                    folder_id: state.folder_id.clone(),
                },
                None,
            )
        };
        let (_, effects, _) = marked.map_err(|_| Pop3Error::Io)?;
        if effects.changed_count != 0 {
            // A POP3 account has no flag write-back, so this is a local state
            // change like any other: lists and counts refetch from it.
            events.emit(&CoreEvent::MailStateChanged(
                crate::events::MailStateChanged {
                    account_ids: effects.account_ids,
                    email_ids: effects.email_ids,
                    source: crate::events::MailChangeSource::User,
                    kind: crate::events::MailStateChangeKind::Flags,
                    changed_count: effects.changed_count,
                    undo_token: None,
                },
            ));
        }
    }
    let mut service = lock_service(service);
    service
        .pop3_mark_initial_sync_completed(account_id, &now())
        .map_err(|_| Pop3Error::Io)
}

fn announce(
    service: &Arc<Mutex<AccountService>>,
    account_id: &str,
    state: &Pop3State,
    stored: StoredMail,
    arrivals: Vec<NewMailMessage>,
    mut checks: crate::events::NotificationChecks,
    events: &Events,
) {
    let log = (stored.total > 0).then(|| events.diagnostics()).flatten();
    if arrivals.is_empty() && log.is_none() {
        return;
    }
    let arrived = arrivals.len();
    let (inbox_mail, notification_mail) = {
        let service = lock_service(service);
        let Ok(account_name) = service.display_name(account_id) else {
            return;
        };
        match service.prepare_inbox_arrivals(account_id, account_name, arrivals, &mut checks) {
            Ok(mails) => mails,
            Err(_) => return,
        }
    };
    if let Some(sink) = log {
        log_new_mail(
            &sink,
            account_id,
            DiagnosticBackend::Pop3,
            folder_alias(&state.folder_id),
            true,
            stored,
            AnnouncedMail::new(arrived, inbox_mail.as_ref(), notification_mail.as_ref()),
        );
    }
    if let Some(inbox_mail) = inbox_mail {
        events.on_inbox_arrivals(&inbox_mail);
    }
    if let Some(notification_mail) = notification_mail {
        // POP3 may notify the host about first-sync history before the
        // completion marker is written. It never ran incremental rules.
        checks.incomplete |= !state.policy.initial_sync_completed;
        events.on_new_mail(
            notification_mail,
            crate::events::NewMailEvidence {
                mailbox_source_id: &state.source_id,
                checks: &checks,
            },
        );
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn backoff(failures: u32) -> Duration {
    Duration::from_secs(1u64 << failures.min(8)).min(MAX_BACKOFF)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::*;
    use crate::{
        accounts::types::CreateAccountRequest,
        events::{CoreEvent, EventSink, NewMail},
        mail::{EmailListQuery, OfflineState},
        pop3::fake_server::{self, Script, Seen, TestMessage},
        secrets::test_support::MemorySecrets,
    };

    const SUITE: &str = "mail-secret";

    #[test]
    fn backoff_is_bounded() {
        assert!(backoff(0) <= Duration::from_secs(1));
        assert!(backoff(2) <= Duration::from_secs(4));
        assert!(backoff(20) <= MAX_BACKOFF);
    }

    #[test]
    fn a_header_block_stops_at_the_blank_line() {
        let raw = b"Subject: hi\r\nFrom: a@b\r\n\r\nbody bytes";
        assert_eq!(header_block(raw), b"Subject: hi\r\nFrom: a@b\r\n\r\n");
        // A message without the separator is its own header.
        assert_eq!(header_block(b"Subject: hi"), b"Subject: hi");
    }

    fn request(port: u16, leave_on_server: &str, days: Option<u16>) -> CreateAccountRequest {
        request_with_policy(port, leave_on_server, days, false)
    }

    fn request_with_policy(
        port: u16,
        leave_on_server: &str,
        days: Option<u16>,
        delete_locally: bool,
    ) -> CreateAccountRequest {
        serde_json::from_value(json!({
            "requestId": Uuid::new_v4().to_string(),
            "config": pop3_config(port, leave_on_server, days, delete_locally),
        }))
        .unwrap()
    }

    /// A POP3 account that optionally asks for its first-sync history to be
    /// marked read. The delete policy is the default one.
    fn request_with(
        port: u16,
        leave_on_server: &str,
        days: Option<u16>,
        mark_history_read: bool,
    ) -> CreateAccountRequest {
        let mut config = pop3_config(port, leave_on_server, days, false);
        config["pop3"]["markHistoryReadOnFirstSync"] = json!(mark_history_read);
        serde_json::from_value(json!({
            "requestId": Uuid::new_v4().to_string(),
            "config": config,
        }))
        .unwrap()
    }

    fn pop3_config(
        port: u16,
        leave_on_server: &str,
        days: Option<u16>,
        delete_locally: bool,
    ) -> serde_json::Value {
        let mut pop3 = json!({
            "host": "127.0.0.1",
            "port": port,
            "tls": "none",
            "username": "alice",
            "leaveOnServer": leave_on_server,
            "deleteOnServerWhenDeletedLocally": delete_locally,
        });
        if let Some(days) = days {
            pop3["leaveOnServerDays"] = json!(days);
        }
        json!({
            "displayName": "POP3",
            "emailAddress": "alice@example.com",
            "providerId": null,
            "backend": "pop3",
            "pop3": pop3,
            "authentication": {
                "kind": "password",
                "mode": "pop3",
                "password": {"action": "replace", "value": SUITE},
            },
            "route": {"kind": "direct"},
        })
    }

    fn update_policy(
        service: &mut AccountService,
        account: &crate::accounts::types::Account,
        port: u16,
        leave_on_server: &str,
        days: Option<u16>,
        delete_locally: bool,
    ) -> Result<crate::accounts::types::Account, crate::AppError> {
        let mut config = pop3_config(port, leave_on_server, days, delete_locally);
        config["authentication"]["password"] = json!({"action": "keep"});
        // Profile fields belong to their own request; the connection input
        // rejects them.
        let object = config.as_object_mut().unwrap();
        object.remove("displayName");
        object.remove("color");
        let request: crate::accounts::types::UpdateConnectionRequest =
            serde_json::from_value(json!({
                "accountId": account.id,
                "expectedRevision": account.revision,
                "connection": config,
            }))
            .unwrap();
        service.update_connection(request)
    }

    fn message(uidl: &str, subject: &str) -> TestMessage {
        TestMessage::new(
            uidl,
            &format!(
                "Subject: {subject}\r\nFrom: Alice <alice@example.com>\r\nTo: bob@example.com\r\n\
                 Message-ID: <{uidl}@example.com>\r\nDate: Tue, 3 Mar 2026 10:00:00 +0000\r\n\r\n\
                 Hello {subject}\r\n"
            ),
        )
    }

    #[derive(Default)]
    struct Arrivals {
        mail: Mutex<Vec<NewMail>>,
        verified: Mutex<Vec<(String, bool)>>,
    }

    impl EventSink for Arrivals {
        fn emit(&self, event: &CoreEvent) {
            if let CoreEvent::NewMail(mail) = event {
                self.mail.lock().unwrap().push(mail.clone());
            }
        }

        fn on_new_mail(&self, mail: NewMail, evidence: crate::NewMailEvidence<'_>) {
            let verified = mail
                .messages
                .iter()
                .all(|m| evidence.is_verified(&m.email_id));
            self.verified
                .lock()
                .unwrap()
                .push((evidence.mailbox_source_id.to_owned(), verified));
            self.emit(&CoreEvent::NewMail(mail));
        }
    }

    impl Arrivals {
        fn counted(&self) -> usize {
            self.mail
                .lock()
                .unwrap()
                .iter()
                .map(|mail| mail.count as usize)
                .sum()
        }

        fn mails(&self) -> Vec<NewMail> {
            self.mail.lock().unwrap().clone()
        }
    }

    struct Harness {
        _directory: TempDir,
        service: Arc<Mutex<AccountService>>,
        account_id: String,
        events: Events,
        arrivals: Arc<Arrivals>,
    }

    /// A runtime of this test's own, as the app tests use: the fake server and
    /// the rounds both run on it, and nothing nests one inside another.
    fn harness(script: Script) -> (Harness, Seen, tokio::runtime::Runtime) {
        harness_with(script, |port| request(port, "keepForever", None))
    }

    fn harness_with(
        script: Script,
        request: impl FnOnce(u16) -> CreateAccountRequest,
    ) -> (Harness, Seen, tokio::runtime::Runtime) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let (port, seen) = runtime.block_on(fake_server::start(script));
        let service = Arc::new(Mutex::new(
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap(),
        ));
        let arrivals = Arc::new(Arrivals::default());
        let account = lock_service(&service).create(request(port)).unwrap();
        let harness = Harness {
            _directory: directory,
            service,
            account_id: account.id,
            events: arrivals.clone(),
            arrivals,
        };
        (harness, seen, runtime)
    }

    fn sync(harness: &Harness, runtime: &tokio::runtime::Runtime) -> Round {
        runtime.block_on(round(
            &harness.service,
            &harness.account_id,
            &harness.events,
        ))
    }

    fn inbox(harness: &Harness) -> String {
        let folders = lock_service(&harness.service)
            .mail_folders(&harness.account_id)
            .unwrap();
        folders
            .into_iter()
            .find(|folder| folder.role == crate::mail::FolderRole::Inbox)
            .unwrap()
            .id
    }

    fn messages(harness: &Harness) -> Vec<crate::mail::EmailSummary> {
        // Resolve the folder first: the service mutex is not re-entrant.
        let folder_id = inbox(harness);
        lock_service(&harness.service)
            .list_emails(&EmailListQuery {
                folder_id: Some(folder_id),
                ..Default::default()
            })
            .unwrap()
            .items
    }

    fn ledger(harness: &Harness) -> Vec<crate::storage::pop3::Pop3LedgerRow> {
        lock_service(&harness.service)
            .pop3_state(&harness.account_id)
            .unwrap()
            .unwrap()
            .ledger
    }

    fn folder_messages(harness: &Harness, role: crate::mail::FolderRole) -> Vec<String> {
        lock_service(&harness.service)
            .list_emails(&EmailListQuery {
                folder_role: Some(role),
                ..Default::default()
            })
            .unwrap()
            .items
            .into_iter()
            .map(|mail| mail.subject)
            .collect()
    }

    fn database(harness: &Harness) -> rusqlite::Connection {
        let db =
            rusqlite::Connection::open(harness._directory.path().join("mailx.sqlite3")).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        db
    }

    fn link_state(harness: &Harness, message_id: &str) -> String {
        database(harness)
            .query_row(
                "SELECT sync_link_state FROM messages WHERE id = ?1",
                [message_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// Schedules a deletion that is due at once, as the 5 second undo window
    /// would after it elapsed.
    fn delete_now(harness: &Harness, message_ids: &[String], permanent: bool) {
        lock_service(&harness.service)
            .schedule_deletion_with(
                message_ids,
                permanent,
                false,
                Utc::now(),
                chrono::Duration::zero(),
            )
            .unwrap();
    }

    fn dele_count(seen: &Seen) -> usize {
        seen.commands()
            .iter()
            .filter(|line| line == &"DELE 1" || line.starts_with("DELE "))
            .count()
    }

    #[test]
    fn pop3_original_is_authoritative_and_corruption_does_not_trigger_retr() {
        use crate::sync::bodies::{BodyManager, FullBodyFetchOutcome};
        let (h, seen, rt) =
            harness(Script::new("alice", SUITE).with_messages(vec![message("m1", "Contract")]));
        assert!(matches!(sync(&h, &rt), Round::Synced));
        let id = messages(&h).remove(0).id;
        let manager = BodyManager::new(&h.service, rt.handle().clone(), None);
        let get = || rt.block_on(manager.fetch_full_outcome(id.clone())).unwrap();
        let before = seen.commands();
        assert!(matches!(get(), FullBodyFetchOutcome::Ready));
        let (path, raw) = {
            let mut svc = lock_service(&h.service);
            svc.offline_clear_all().unwrap();
            let blob = svc.export_message_blob(&id).unwrap();
            (
                svc.body_blobs()
                    .root_path()
                    .join(&blob.sha256[..2])
                    .join(&blob.sha256),
                blob,
            )
        };
        assert!(matches!(get(), FullBodyFetchOutcome::Ready));
        std::fs::write(&path, b"invalid").unwrap();
        assert!(matches!(
            get(),
            FullBodyFetchOutcome::PermanentFailure(crate::mail::BodyFailureCode::Corrupt)
        ));
        assert_eq!(
            lock_service(&h.service).export_message_blob(&id).unwrap(),
            raw
        );
        assert_eq!(seen.commands(), before);
    }

    #[test]
    fn a_round_stores_new_mail_and_the_next_round_fetches_nothing() {
        let (harness, seen, runtime) = harness(
            Script::new("alice", SUITE)
                .with_messages(vec![message("m1", "First"), message("m2", "Second")]),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));

        let stored = messages(&harness);
        assert_eq!(stored.len(), 2);
        assert!(
            stored
                .iter()
                .all(|mail| mail.offline_state == OfflineState::OfflineReady)
        );
        assert_eq!(harness.arrivals.counted(), 2);

        // One round is one session: the server never saw two open at once, and
        // the round announces itself only once.
        assert_eq!(seen.peak_concurrent(), 1);
        assert_eq!(harness.arrivals.mails().len(), 1);

        let rows = ledger(&harness);
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row.state == crate::storage::pop3::Pop3LedgerState::Fetched)
        );
        assert!(rows.iter().all(|row| row.uidl_kind == "uidl"));
        assert!(rows.iter().all(|row| row.message_id.is_some()));

        // A second round sees the same identities and reads nothing again.
        let retr_before = seen
            .commands()
            .iter()
            .filter(|line| line.starts_with("RETR"))
            .count();
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let retr_after = seen
            .commands()
            .iter()
            .filter(|line| line.starts_with("RETR"))
            .count();
        assert_eq!(retr_after, retr_before, "a known message was fetched twice");
        assert_eq!(messages(&harness).len(), 2);
    }

    /// Subjects of the inbox messages still unread, in a stable order so a
    /// test can compare the whole set rather than the list's sort.
    fn unread(harness: &Harness) -> Vec<String> {
        let mut subjects: Vec<String> = messages(harness)
            .into_iter()
            .filter(|mail| !mail.is_read)
            .map(|mail| mail.subject)
            .collect();
        subjects.sort();
        subjects
    }

    #[test]
    fn the_history_read_option_stays_off_and_touches_nothing() {
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE)
                .with_messages(vec![message("m1", "First"), message("m2", "Second")]),
            |port| request_with(port, "keepForever", None, false),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));

        // Off by default: every stored message keeps the state the server gave
        // it, and a later arrival is not marked either.
        assert_eq!(unread(&harness), vec!["First", "Second"]);
        seen.deliver(message("m3", "Third"));
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(unread(&harness), vec!["First", "Second", "Third"]);
        let source = lock_service(&harness.service)
            .get(&harness.account_id)
            .unwrap()
            .mailbox_source_id;
        assert_eq!(
            *harness.arrivals.verified.lock().unwrap(),
            [(source.clone(), false), (source, true)]
        );
    }

    #[test]
    fn the_history_read_option_marks_only_the_first_round() {
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE)
                .with_messages(vec![message("m1", "First"), message("m2", "Second")]),
            |port| request_with(port, "keepForever", None, true),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));

        // The first complete round is what the option is for: the mail that
        // was already on the server reads as settled...
        assert!(unread(&harness).is_empty(), "{:?}", messages(&harness));
        assert_eq!(messages(&harness).len(), 2);
        // ...and it is the mailbox's past, not news, so nothing is announced
        // for it — that is the flood the option exists to prevent.
        assert_eq!(harness.arrivals.counted(), 0);

        // ...and the option is spent. A message that arrives afterwards keeps
        // the server's state even though the setting is still on.
        seen.deliver(message("m3", "Third"));
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(unread(&harness), vec!["Third"]);
        // A later arrival is ordinary new mail again.
        assert_eq!(harness.arrivals.counted(), 1);
    }

    #[test]
    fn an_empty_first_round_also_spends_the_history_read_option() {
        let (harness, seen, runtime) = harness_with(Script::new("alice", SUITE), |port| {
            request_with(port, "keepForever", None, true)
        });
        // Nothing is on the server yet, so the first round marks nothing — but
        // it is still the account's first complete round.
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert!(messages(&harness).is_empty());

        // Mail arriving afterwards was never part of the history.
        seen.deliver(message("m1", "Later"));
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(unread(&harness), vec!["Later"]);
    }

    #[test]
    fn a_message_over_the_size_limit_keeps_its_header_only() {
        let big = message("big", "Huge").reported_as(render::MAX_MESSAGE_BYTES + 1);
        let (harness, seen, runtime) =
            harness(Script::new("alice", SUITE).with_messages(vec![big]));

        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let stored = messages(&harness);
        assert_eq!(stored.len(), 1, "an oversized message must stay visible");
        assert_eq!(stored[0].offline_state, OfflineState::BodyUnavailable);
        assert_eq!(stored[0].body_state, crate::mail::BodyState::Failed);
        assert!(
            seen.commands().iter().all(|line| !line.starts_with("RETR")),
            "an oversized message must not be downloaded"
        );
        let rows = ledger(&harness);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].state,
            crate::storage::pop3::Pop3LedgerState::BodySkipped
        );

        // It is not retried every round either.
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(ledger(&harness).len(), 1);
        assert!(seen.commands().iter().all(|line| !line.starts_with("RETR")));
    }

    #[test]
    fn a_server_without_uidl_identifies_mail_by_fingerprint() {
        let (harness, seen, runtime) = harness(
            Script::new("alice", SUITE)
                .without_uidl()
                .with_messages(vec![message("m1", "First"), message("m2", "Second")]),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));

        let rows = ledger(&harness);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.uidl_kind == "fingerprint"));
        assert!(
            rows.iter()
                .all(|row| crate::pop3::identity::is_fingerprint(&row.uidl)),
            "a session number must never become an identity"
        );

        // New mail arrives at the front, so every message number moves. The
        // known messages keep their identity and are not fetched again.
        seen.deliver(message("m0", "Zeroth"));
        let retr_before = seen
            .commands()
            .iter()
            .filter(|line| line.starts_with("RETR"))
            .count();
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let retr_after = seen
            .commands()
            .iter()
            .filter(|line| line.starts_with("RETR"))
            .count();
        assert_eq!(retr_after, retr_before + 1, "only the new message is read");
        assert_eq!(messages(&harness).len(), 3);
        assert_eq!(ledger(&harness).len(), 3);
    }

    #[test]
    fn renumbered_uidls_keep_the_message_and_its_place() {
        let (harness, seen, runtime) = harness(
            Script::new("alice", SUITE)
                .with_messages(vec![message("m1", "First"), message("m2", "Second")]),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let before = messages(&harness).len();

        // The server renumbers its maildrop in bulk, as some do after a restore.
        seen.renumber("m1", "n1");
        seen.renumber("m2", "n2");
        let retr_before = seen
            .commands()
            .iter()
            .filter(|line| line.starts_with("RETR"))
            .count();
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let retr_after = seen
            .commands()
            .iter()
            .filter(|line| line.starts_with("RETR"))
            .count();

        assert_eq!(
            retr_after, retr_before,
            "a renumbering must not download again"
        );
        assert_eq!(messages(&harness).len(), before);
        let rows = ledger(&harness);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.uidl.starts_with('n')));
        assert!(
            rows.iter()
                .all(|row| row.state == crate::storage::pop3::Pop3LedgerState::Fetched)
        );
    }

    #[test]
    fn a_probe_keeps_the_policy_the_user_chose() {
        // The user chose a deleting policy on a server that turns out to have
        // no UIDL. The probe records that fact and leaves the choice alone.
        let (harness, _seen, runtime) = harness_with(
            Script::new("alice", SUITE)
                .without_uidl()
                .with_messages(vec![message("m1", "First")]),
            |port| request(port, "deleteAfterFetch", None),
        );
        let before = lock_service(&harness.service)
            .pop3_state(&harness.account_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            before.policy.leave_on_server,
            crate::accounts::types::LeaveOnServerPolicy::DeleteAfterFetch
        );

        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let after = lock_service(&harness.service)
            .pop3_state(&harness.account_id)
            .unwrap()
            .unwrap();
        assert_eq!(after.policy.supports_uidl, Some(false));
        assert_eq!(
            after.policy.leave_on_server,
            crate::accounts::types::LeaveOnServerPolicy::DeleteAfterFetch,
            "a probe must never rewrite the user's choice"
        );
        // And the choice survives a restart as well.
        assert_eq!(
            lock_service(&harness.service)
                .get(&harness.account_id)
                .unwrap()
                .connection
                .pop3()
                .unwrap()
                .leave_on_server,
            crate::accounts::types::LeaveOnServerPolicy::DeleteAfterFetch
        );
    }

    #[test]
    fn saving_the_server_copy_policy_keeps_only_combinations_the_worker_honours() {
        let (harness, _seen, _runtime) =
            harness(Script::new("alice", SUITE).with_messages(vec![message("m1", "First")]));
        let port = lock_service(&harness.service)
            .get(&harness.account_id)
            .unwrap()
            .connection
            .pop3()
            .unwrap()
            .port;

        // Legal pairs save, and the saved values read back exactly.
        for (policy, days, delete_locally) in [
            ("keepForever", None, false),
            ("deleteAfterFetch", None, false),
            ("deleteAfterFetch", None, true),
            ("deleteAfterDays", Some(7), true),
        ] {
            let saved = {
                let mut service = lock_service(&harness.service);
                let current = service.get(&harness.account_id).unwrap();
                update_policy(&mut service, &current, port, policy, days, delete_locally)
            }
            .unwrap_or_else(|error| {
                panic!("{policy} with delete_locally={delete_locally}: {error:?}")
            });
            let pop3 = saved.connection.pop3().unwrap().clone();
            assert_eq!(pop3.leave_on_server.as_db_str(), policy);
            assert_eq!(pop3.leave_on_server_days, days);
            assert_eq!(pop3.delete_on_server_when_deleted_locally, delete_locally);
        }

        // `keepForever` plus the linkage is refused, flagged on the field the
        // form must show, and nothing is written by the refused save.
        let refused = {
            let mut service = lock_service(&harness.service);
            let current = service.get(&harness.account_id).unwrap();
            update_policy(&mut service, &current, port, "keepForever", None, true)
        };
        let error = refused.unwrap_err();
        assert_eq!(error.code, crate::ErrorCode::Validation);
        assert_eq!(
            error.field.as_deref(),
            Some("pop3.deleteOnServerWhenDeletedLocally")
        );
        assert_eq!(
            lock_service(&harness.service)
                .get(&harness.account_id)
                .unwrap()
                .connection
                .pop3()
                .unwrap()
                .leave_on_server,
            crate::accounts::types::LeaveOnServerPolicy::DeleteAfterDays
        );

        // Creating the same contradiction is refused too.
        let create: CreateAccountRequest = serde_json::from_value(json!({
            "requestId": Uuid::new_v4().to_string(),
            "config": pop3_config(port, "keepForever", None, true),
        }))
        .unwrap();
        let error = lock_service(&harness.service).create(create).unwrap_err();
        assert_eq!(error.code, crate::ErrorCode::Validation);
        assert_eq!(
            error.field.as_deref(),
            Some("pop3.deleteOnServerWhenDeletedLocally")
        );
    }

    #[test]
    fn a_keep_forever_row_can_never_delete_from_the_server_even_if_it_says_otherwise() {
        // A row written by an older build could carry both `keepForever` and
        // the linkage. New saves refuse that, but the worker must still keep
        // every server copy it finds in such a row.
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE).with_messages(vec![message("m1", "First")]),
            |port| request_with_policy(port, "keepForever", None, false),
        );
        database(&harness)
            .execute(
                "UPDATE pop3_connections SET delete_on_server_when_deleted_locally = 1",
                [],
            )
            .unwrap();
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let stored = messages(&harness);
        delete_now(&harness, &[stored[0].id.clone()], false);
        assert!(matches!(sync(&harness, &runtime), Round::Synced));

        assert_eq!(dele_count(&seen), 0, "keepForever must never send DELE");
        assert_eq!(seen.maildrop_len(), 1);
        let rows = ledger(&harness);
        assert!(rows[0].deleted_locally_at.is_some());
        assert_ne!(
            rows[0].state,
            crate::storage::pop3::Pop3LedgerState::DeletePending,
            "keepForever must not advance a local delete to delete_pending"
        );
        assert_eq!(
            folder_messages(&harness, crate::mail::FolderRole::Trash),
            ["First"]
        );
    }

    #[test]
    fn keep_forever_never_deletes_on_the_server_even_when_the_user_deletes() {
        // `keepForever` with no local-delete linkage: the user keeps every
        // server copy, so deleting here must never send `DELE`.
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE).with_messages(vec![message("m1", "First")]),
            |port| request_with_policy(port, "keepForever", None, false),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let stored = messages(&harness);
        assert_eq!(stored.len(), 1);

        // Deleting moves it into the local Trash and detaches it from the
        // server; nothing is ever sent to the server for it.
        delete_now(&harness, &[stored[0].id.clone()], false);
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert!(folder_messages(&harness, crate::mail::FolderRole::Inbox).is_empty());
        assert_eq!(
            folder_messages(&harness, crate::mail::FolderRole::Trash),
            ["First"]
        );
        assert_eq!(link_state(&harness, &stored[0].id), "detached");
        let trashed = lock_service(&harness.service)
            .list_emails(&EmailListQuery {
                folder_role: Some(crate::mail::FolderRole::Trash),
                ..Default::default()
            })
            .unwrap()
            .items;
        assert_eq!(trashed.len(), 1);
        let ledger_rows = ledger(&harness);
        assert_eq!(ledger_rows.len(), 1);
        assert_eq!(
            ledger_rows[0].state,
            crate::storage::pop3::Pop3LedgerState::Fetched
        );
        assert!(ledger_rows[0].deleted_locally_at.is_some());
        assert_eq!(dele_count(&seen), 0, "keepForever must never send DELE");

        // So it is not fetched back into Inbox on any later round.
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert!(folder_messages(&harness, crate::mail::FolderRole::Inbox).is_empty());
        assert_eq!(
            folder_messages(&harness, crate::mail::FolderRole::Trash),
            ["First"]
        );

        // Emptying Trash for good deletes the local copy only: the server
        // keeps its message, because the user asked it to.
        delete_now(&harness, &[trashed[0].id.clone()], true);
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert!(folder_messages(&harness, crate::mail::FolderRole::Trash).is_empty());
        assert_eq!(dele_count(&seen), 0);
        assert_eq!(
            seen.maildrop_len(),
            1,
            "the server copy must survive emptying Trash"
        );
    }

    #[test]
    fn a_message_that_was_never_fully_stored_is_never_deleted_on_the_server() {
        // The policy would delete after a fetch, but this message only ever
        // arrived as a header. Deleting it there would destroy the only
        // complete copy; the server must keep it.
        let big = message("big", "Huge").reported_as(render::MAX_MESSAGE_BYTES + 1);
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE).with_messages(vec![big]),
            |port| request(port, "deleteAfterFetch", None),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(
            dele_count(&seen),
            0,
            "an unstored body must never be deleted"
        );
        assert_eq!(seen.maildrop_len(), 1);
        assert_eq!(
            ledger(&harness)[0].state,
            crate::storage::pop3::Pop3LedgerState::BodySkipped
        );

        // Later rounds keep it that way; nothing drifts into a deletion.
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(dele_count(&seen), 0);
        assert_eq!(seen.maildrop_len(), 1);
        assert_eq!(messages(&harness).len(), 1);
    }

    #[test]
    fn delete_after_fetch_removes_the_server_copy_once_the_body_is_stored() {
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE)
                .with_messages(vec![message("m1", "First"), message("m2", "Second")]),
            |port| request(port, "deleteAfterFetch", None),
        );
        assert_eq!(
            dele_count(&seen),
            0,
            "nothing may be deleted before a round"
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));

        // The bodies landed first; only then were the DELEs issued, in the
        // same session, and only then did QUIT commit them.
        let commands = seen.commands();
        let first_dele = commands.iter().position(|line| line.starts_with("DELE "));
        let last_retr = commands.iter().rposition(|line| line.starts_with("RETR "));
        assert!(
            first_dele
                .zip(last_retr)
                .is_some_and(|(dele, retr)| dele > retr),
            "a message must be stored before it is deleted: {commands:?}"
        );
        assert_eq!(dele_count(&seen), 2);
        let quit = commands.iter().rposition(|line| line == "QUIT").unwrap();
        assert!(first_dele.unwrap() < quit);
        assert_eq!(seen.maildrop_len(), 0, "QUIT committed both deletions");

        // Both messages stay readable locally. Detaching waits for the next
        // listing: a `DELE` this round is not a deletion yet.
        let stored = messages(&harness);
        assert_eq!(stored.len(), 2);
        assert!(
            stored
                .iter()
                .all(|mail| mail.offline_state == OfflineState::OfflineReady)
        );
        assert!(
            ledger(&harness)
                .iter()
                .all(|row| row.state == crate::storage::pop3::Pop3LedgerState::DeleteIssued),
            "a DELE is not a deletion until the next listing confirms it"
        );
        assert!(
            stored
                .iter()
                .all(|mail| link_state(&harness, &mail.id) == "linked")
        );

        // The next listing no longer has them: that is what confirms it.
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert!(
            ledger(&harness)
                .iter()
                .all(|row| row.state == crate::storage::pop3::Pop3LedgerState::Deleted)
        );
        assert!(
            stored
                .iter()
                .all(|mail| link_state(&harness, &mail.id) == "detached")
        );
        assert_eq!(messages(&harness).len(), 2);
    }

    #[test]
    fn delete_after_days_waits_for_the_clock() {
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE).with_messages(vec![message("m1", "First")]),
            |port| request(port, "deleteAfterDays", Some(7)),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(messages(&harness).len(), 1);
        assert_eq!(dele_count(&seen), 0, "a fresh message is not due yet");

        // A second round later in the day still must not delete it.
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(dele_count(&seen), 0);

        // Age the fetch past the policy. The clock is the complete fetch
        // (`fetched_at`), which is the provisional anchor of Phase 4 §5 Q3.
        database(&harness)
            .execute(
                "UPDATE pop3_uidl_state SET fetched_at = '2000-01-01T00:00:00.000Z'",
                [],
            )
            .unwrap();
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(dele_count(&seen), 1);
        assert_eq!(seen.maildrop_len(), 0);

        // The next round confirms the deletion and keeps the local copy.
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(
            ledger(&harness)[0].state,
            crate::storage::pop3::Pop3LedgerState::Deleted
        );
        let stored = messages(&harness);
        assert_eq!(stored.len(), 1);
        assert_eq!(link_state(&harness, &stored[0].id), "detached");
        assert_eq!(stored[0].offline_state, OfflineState::OfflineReady);
    }

    #[test]
    fn a_local_delete_advances_the_server_copy_when_the_user_asked_for_it() {
        // A days policy that has not expired yet: the fetch policy alone is
        // not what deletes. The user's separate "delete there when I delete
        // here" switch is.
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE).with_messages(vec![message("m1", "First")]),
            |port| request_with_policy(port, "deleteAfterDays", Some(30), true),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let stored = messages(&harness);
        delete_now(&harness, &[stored[0].id.clone()], false);
        // `execute_local_deletions` ran offline and queued the server copy.
        assert!(matches!(sync(&harness, &runtime), Round::Synced));

        let rows = ledger(&harness);
        assert_eq!(
            rows[0].state,
            crate::storage::pop3::Pop3LedgerState::DeleteIssued,
            "a local delete with the linkage on must reach the server"
        );
        assert!(rows[0].deleted_locally_at.is_some());
        assert_eq!(dele_count(&seen), 1);
        assert_eq!(seen.maildrop_len(), 0);
        assert_eq!(link_state(&harness, &stored[0].id), "detached");

        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(
            ledger(&harness)[0].state,
            crate::storage::pop3::Pop3LedgerState::Deleted
        );
    }

    #[test]
    fn a_server_without_uidl_is_never_deleted_by_a_local_delete() {
        // Without stable identities a cross-round delete cannot be confirmed,
        // so the linkage does not queue one; the user still gets the fetch
        // policy they chose, which does not need the ledger to agree.
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE)
                .without_uidl()
                .with_messages(vec![message("m1", "First")]),
            |port| request_with_policy(port, "deleteAfterDays", Some(30), true),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let stored = messages(&harness);
        delete_now(&harness, &[stored[0].id.clone()], false);
        assert!(matches!(sync(&harness, &runtime), Round::Synced));

        let rows = ledger(&harness);
        assert!(rows[0].deleted_locally_at.is_some());
        assert_ne!(
            rows[0].state,
            crate::storage::pop3::Pop3LedgerState::DeletePending,
            "a fingerprint identity must not be queued for a cross-round delete"
        );
        assert_eq!(dele_count(&seen), 0);
        assert_eq!(seen.maildrop_len(), 1);
        assert!(folder_messages(&harness, crate::mail::FolderRole::Inbox).is_empty());
        assert_eq!(
            folder_messages(&harness, crate::mail::FolderRole::Trash),
            ["First"]
        );
    }

    #[test]
    fn delete_after_fetch_still_deletes_when_the_server_has_no_uidl() {
        // The user asked for it, and the policy does not need a cross-round
        // identity: the DELE is issued in the session that fetched the body.
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE)
                .without_uidl()
                .with_messages(vec![message("m1", "First")]),
            |port| request(port, "deleteAfterFetch", None),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(seen.maildrop_len(), 0);
        assert_eq!(messages(&harness).len(), 1);
    }

    #[test]
    fn a_dropped_connection_rolls_back_and_the_next_round_deletes() {
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE)
                .dropping_after_dele()
                .with_messages(vec![message("m1", "First")]),
            |port| request(port, "deleteAfterFetch", None),
        );
        // The connection dies right after DELE: QUIT never commits it and the
        // server still holds the message.
        assert!(matches!(sync(&harness, &runtime), Round::Retry));
        assert_eq!(dele_count(&seen), 1);
        assert_eq!(seen.maildrop_len(), 1, "a dropped session rolls DELE back");
        assert_eq!(messages(&harness).len(), 1, "the body is still stored");
        let rows = ledger(&harness);
        assert_eq!(
            rows[0].state,
            crate::storage::pop3::Pop3LedgerState::DeleteIssued,
            "the attempt is recorded, not the deletion"
        );

        // The next round sees it still listed and reverts it before retrying.
        seen.stop_dropping();
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(seen.maildrop_len(), 0);
        assert!(
            harness
                .arrivals
                .verified
                .lock()
                .unwrap()
                .iter()
                .all(|(_, verified)| !verified)
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(
            ledger(&harness)[0].state,
            crate::storage::pop3::Pop3LedgerState::Deleted
        );
    }

    #[test]
    fn a_refused_quit_never_marks_a_message_deleted() {
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE)
                .refusing_quit()
                .with_messages(vec![message("m1", "First")]),
            |port| request(port, "deleteAfterFetch", None),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Retry));
        assert_eq!(dele_count(&seen), 1);
        assert_eq!(seen.maildrop_len(), 1, "a refused QUIT commits nothing");
        assert_eq!(
            ledger(&harness)[0].state,
            crate::storage::pop3::Pop3LedgerState::DeleteIssued
        );
        // Never `deleted` while the server still lists it.
        assert_eq!(messages(&harness).len(), 1);

        seen.allow_quit();
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(seen.maildrop_len(), 0);
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        assert_eq!(
            ledger(&harness)[0].state,
            crate::storage::pop3::Pop3LedgerState::Deleted
        );
    }

    #[test]
    fn a_local_delete_lands_even_when_the_server_cannot_be_reached() {
        let (harness, seen, runtime) =
            harness(Script::new("alice", SUITE).with_messages(vec![message("m1", "First")]));
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let stored = messages(&harness);

        // The server goes away; the account keeps its endpoint and its trust.
        seen.stop();
        runtime.block_on(async {
            tokio::time::sleep(Duration::from_millis(200)).await;
        });

        delete_now(&harness, &[stored[0].id.clone()], false);
        // The round cannot reach the server, but the device deletion is done.
        assert!(matches!(sync(&harness, &runtime), Round::Retry));
        assert!(folder_messages(&harness, crate::mail::FolderRole::Inbox).is_empty());
        assert_eq!(
            folder_messages(&harness, crate::mail::FolderRole::Trash),
            ["First"]
        );
        // And the local copy is not routed to the server as an IMAP deletion
        // by the write-back either.
        let end = runtime.block_on(crate::sync::writeback::run_round(
            &harness.service,
            &harness.account_id,
        ));
        assert!(matches!(end, crate::sync::writeback::RoundEnd::Done(_)));
    }

    #[test]
    fn a_pop3_account_never_enters_the_imap_write_back() {
        let (harness, seen, runtime) = harness_with(
            Script::new("alice", SUITE).with_messages(vec![message("m1", "First")]),
            |port| request(port, "deleteAfterFetch", None),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let stored = messages(&harness);
        delete_now(&harness, &[stored[0].id.clone()], false);

        // The write-back round is the IMAP/EWS path; for POP3 it must only run
        // the device deletion and then stop, never open a connection.
        let commands_before = seen.commands().len();
        let end = runtime.block_on(crate::sync::writeback::run_round(
            &harness.service,
            &harness.account_id,
        ));
        assert!(matches!(end, crate::sync::writeback::RoundEnd::Done(_)));
        assert_eq!(
            seen.commands().len(),
            commands_before,
            "write-back must not reach a POP3 endpoint"
        );
        assert!(folder_messages(&harness, crate::mail::FolderRole::Inbox).is_empty());
    }

    #[test]
    fn mail_moved_into_the_local_trash_is_not_fetched_back_into_the_inbox() {
        let (harness, seen, runtime) = harness(
            Script::new("alice", SUITE)
                .with_messages(vec![message("m1", "First"), message("m2", "Second")]),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let stored = messages(&harness);
        assert_eq!(stored.len(), 2);
        let moved = stored
            .iter()
            .find(|mail| mail.subject == "First")
            .unwrap()
            .id
            .clone();
        let trash = lock_service(&harness.service)
            .mail_folders(&harness.account_id)
            .unwrap()
            .into_iter()
            .find(|folder| folder.role == crate::mail::FolderRole::Trash)
            .unwrap()
            .id;

        let queued = lock_service(&harness.service)
            .schedule_move(
                std::slice::from_ref(&moved),
                &trash,
                crate::storage::moves::MoveMode::All,
                Utc::now(),
                chrono::Duration::seconds(5),
            )
            .unwrap();
        assert!(queued.immediate, "a local target is moved at once");

        // The server still lists both messages; the round must not fetch the
        // one the user filed away back into the inbox.
        let retr_before = seen
            .commands()
            .iter()
            .filter(|line| line.starts_with("RETR"))
            .count();
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let retr_after = seen
            .commands()
            .iter()
            .filter(|line| line.starts_with("RETR"))
            .count();
        assert_eq!(retr_after, retr_before, "a moved message was fetched again");

        assert_eq!(
            folder_messages(&harness, crate::mail::FolderRole::Inbox),
            ["Second"]
        );
        let in_trash = lock_service(&harness.service)
            .list_emails(&EmailListQuery {
                folder_role: Some(crate::mail::FolderRole::Trash),
                ..Default::default()
            })
            .unwrap()
            .items;
        assert_eq!(in_trash.len(), 1);
        assert_eq!(in_trash[0].id, moved, "the row keeps its local id");
        assert_eq!(link_state(&harness, &moved), "detached");

        // The ledger row now knows the user put it away.
        let row = ledger(&harness)
            .into_iter()
            .find(|row| row.message_id.as_deref() == Some(moved.as_str()))
            .unwrap();
        assert!(row.deleted_locally_at.is_some());
        assert_eq!(dele_count(&seen), 0, "keepForever must never send DELE");
    }

    #[test]
    fn mail_restored_from_the_local_trash_is_not_fetched_again() {
        let (harness, seen, runtime) = harness(
            Script::new("alice", SUITE)
                .with_messages(vec![message("m1", "First"), message("m2", "Second")]),
        );
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let stored = messages(&harness);
        let restored = stored
            .iter()
            .find(|mail| mail.subject == "First")
            .unwrap()
            .id
            .clone();
        let folders = lock_service(&harness.service)
            .mail_folders(&harness.account_id)
            .unwrap();
        let folder = |role: crate::mail::FolderRole| {
            folders
                .iter()
                .find(|folder| folder.role == role)
                .unwrap()
                .id
                .clone()
        };
        let inbox = folder(crate::mail::FolderRole::Inbox);
        let trash = folder(crate::mail::FolderRole::Trash);

        let moved = lock_service(&harness.service)
            .schedule_move(
                std::slice::from_ref(&restored),
                &trash,
                crate::storage::moves::MoveMode::All,
                Utc::now(),
                chrono::Duration::seconds(5),
            )
            .unwrap();
        assert!(moved.immediate);
        let back = lock_service(&harness.service)
            .schedule_move(
                std::slice::from_ref(&restored),
                &inbox,
                crate::storage::moves::MoveMode::All,
                Utc::now(),
                chrono::Duration::seconds(5),
            )
            .unwrap();
        assert!(back.immediate, "a POP3 restore is done at once");
        assert_eq!(back.server_copies_gone, 0);
        assert_eq!(link_state(&harness, &restored), "linked");

        // The server still lists both UIDLs; the round must neither download the
        // restored message again nor store a second row for it.
        let retr_before = seen
            .commands()
            .iter()
            .filter(|line| line.starts_with("RETR"))
            .count();
        assert!(matches!(sync(&harness, &runtime), Round::Synced));
        let retr_after = seen
            .commands()
            .iter()
            .filter(|line| line.starts_with("RETR"))
            .count();
        assert_eq!(
            retr_after, retr_before,
            "a restored message was fetched again"
        );

        // Both fixtures share one `Date:` header, so `received_at` ties and the
        // list breaks the tie on `m.id`, a random UUID. Compare the set, as
        // `unread` does, instead of an order the fixture never fixed.
        let mut inbox_subjects = folder_messages(&harness, crate::mail::FolderRole::Inbox);
        inbox_subjects.sort();
        assert_eq!(inbox_subjects, ["First", "Second"]);
        assert_eq!(
            folder_messages(&harness, crate::mail::FolderRole::Trash),
            Vec::<String>::new()
        );
        let row = ledger(&harness)
            .into_iter()
            .find(|row| row.message_id.as_deref() == Some(restored.as_str()))
            .unwrap();
        assert!(row.deleted_locally_at.is_none());
        assert_eq!(row.state, crate::storage::pop3::Pop3LedgerState::Fetched);
        assert_eq!(dele_count(&seen), 0, "keepForever must never send DELE");
    }

    #[test]
    fn fetched_pop3_arrivals_emit_mail_state_changed_for_ui_refresh() {
        #[derive(Default)]
        struct Collector {
            state_changes: Mutex<Vec<crate::events::MailStateChanged>>,
        }
        impl EventSink for Collector {
            fn emit(&self, event: &CoreEvent) {
                if let CoreEvent::MailStateChanged(change) = event {
                    self.state_changes.lock().unwrap().push(change.clone());
                }
            }
        }

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let script = Script::new("alice", "mail-secret")
            .with_messages(vec![message("u1", "New POP3 notification")]);
        let (port, _seen) = runtime.block_on(fake_server::start(script));
        let service = Arc::new(Mutex::new(
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap(),
        ));
        let collector = Arc::new(Collector::default());
        let events: Events = collector.clone();
        let account = lock_service(&service)
            .create(request(port, "keepForever", None))
            .unwrap();

        assert!(matches!(
            runtime.block_on(round(&service, &account.id, &events)),
            Round::Synced
        ));
        let changes = collector.state_changes.lock().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].account_ids, vec![account.id]);
        assert_eq!(changes[0].changed_count, 1);
        assert_eq!(changes[0].email_ids.len(), 1);
        assert_eq!(changes[0].source, crate::events::MailChangeSource::User);
    }

    #[test]
    fn manual_pop3_drains_due_local_deletions_without_connecting_on_start_wake() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = TempDir::new().unwrap();
        let script = Script::new("alice", "mail-secret")
            .with_messages(vec![message("u1", "Manual POP3 message")]);
        let (port, seen) = runtime.block_on(fake_server::start(script));
        let service = Arc::new(Mutex::new(
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap(),
        ));
        let events: Events = Arc::new(|_: &CoreEvent| {});
        let account = lock_service(&service)
            .create(request(port, "keepForever", None))
            .unwrap();

        // Populate one message first, then switch the account to Manual.
        assert!(matches!(
            runtime.block_on(round(&service, &account.id, &events)),
            Round::Synced
        ));
        let count_after_seed = seen.connections();
        lock_service(&service)
            .update_profile(crate::accounts::types::UpdateProfileRequest {
                account_id: account.id.clone(),
                profile: crate::accounts::types::AccountProfileInput {
                    display_name: account.display_name.clone(),
                    color: account.color.clone(),
                    sender_name: account.sender_name.clone(),
                    use_provider_icon: account.use_provider_icon,
                    sync_window: account.sync_window,
                    sync_interval: Some(crate::settings::SyncInterval::Manual),
                    offline_window: account.offline_window,
                },
            })
            .unwrap();

        let manager = Pop3Manager::new(&service, runtime.handle().clone(), events);
        manager.start(&account.id);
        runtime.block_on(async {
            tokio::time::sleep(Duration::from_millis(60)).await;
        });
        // Repeated non-explicit start() wakes (e.g. from local deletion scheduling)
        // must never open a POP3 connection while in Manual mode.
        manager.start(&account.id);
        manager.start(&account.id);
        runtime.block_on(async {
            tokio::time::sleep(Duration::from_millis(80)).await;
        });
        assert_eq!(
            seen.connections(),
            count_after_seed,
            "Manual POP3 must not connect on startup or non-explicit start() wakes"
        );
        manager.shutdown();
    }
}
