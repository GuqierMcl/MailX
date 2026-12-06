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
use tokio::{sync::Notify, task::JoinHandle, time::sleep};
use uuid::Uuid;

use crate::{
    accounts::{AccountService, backend::MailBackend, lock_service, pop3::Pop3State},
    events::{CoreEvent, Events, NewMail, NewMailMessage},
    mail::{BodyFailureCode, MailAddress, render},
    pop3::{self, Pop3Error, Session, identity},
    storage::{
        pop3::{Pop3LedgerRow, Pop3LedgerState, Pop3MessageStore, Pop3ServerCapabilities},
        sequenced::{SequencedBody, SequencedMessage},
    },
    sync::headers::MessageRecord,
};

/// Wait between rounds while the app is in front.
const ACTIVE_INTERVAL: Duration = Duration::from_secs(60);
/// Wait between rounds in the background. POP3 has no IDLE and every round
/// logs in again, so it polls less often than IMAP.
const BACKGROUND_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Retry delay after a transient failure.
const MAX_BACKOFF: Duration = Duration::from_secs(5 * 60);
/// Tombstones older than this are dropped from the ledger.
const TOMBSTONE_RETENTION_DAYS: i64 = 90;

struct Worker {
    task: JoinHandle<()>,
    wake: Arc<Notify>,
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
            self.events.clone(),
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
    events: Events,
) {
    let mut failures = 0u32;
    loop {
        let outcome = round(&service, &account_id, &events).await;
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

/// One complete round. The connection is closed before returning, whatever
/// the outcome, so an account never holds its maildrop across a wait.
async fn round(service: &Arc<Mutex<AccountService>>, account_id: &str, events: &Events) -> Round {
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
    // there is nothing to list, nothing to reconcile and nothing to read.
    if session.stat().await? == 0 && state.ledger.is_empty() {
        let quit = session.quit().await;
        return Ok(if quit.is_ok() {
            Round::Synced
        } else {
            Round::Retry
        });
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
    {
        let now = now();
        let mut service = lock_service(service);
        service
            .pop3_reconcile_absences(account_id, &state.source_id, uidl_kind, &present, &now)
            .map_err(|_| Pop3Error::Io)?;
        let cutoff = (Utc::now() - chrono::Duration::days(TOMBSTONE_RETENTION_DAYS)).to_rfc3339();
        let _ = service.pop3_cleanup_tombstones(account_id, &state.source_id, &cutoff);
    }

    let arrivals = fetch(service, account_id, &state, &mut session, uidl_kind, fresh).await?;

    {
        let now = now();
        let seen: Vec<String> = present.into_iter().collect();
        let mut service = lock_service(service);
        let _ = service.pop3_touch_ledger(account_id, &state.source_id, &seen, &now);
    }

    let quit = session.quit().await;
    if !arrivals.is_empty() {
        announce(service, account_id, arrivals, events);
    }
    Ok(if quit.is_ok() {
        Round::Synced
    } else {
        Round::Retry
    })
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
) -> Result<Vec<NewMailMessage>, Pop3Error> {
    let mut arrivals = Vec::new();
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
            let message = SequencedMessage {
                message_id: Uuid::new_v4().to_string(),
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
            continue;
        }

        let raw = match session.retr(candidate.number).await {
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
                Err(_) => Prepared::Failed(BodyFailureCode::Protocol),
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
        if let Some(arrival) = arrival {
            arrivals.push(arrival);
        }
    }
    Ok(arrivals)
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
    Some(NewMailMessage {
        email_id: message.message_id.clone(),
        from,
        subject: message.header.subject.clone(),
        received_at: message.header.received_at.clone(),
    })
}

fn announce(
    service: &Arc<Mutex<AccountService>>,
    account_id: &str,
    arrivals: Vec<NewMailMessage>,
    events: &Events,
) {
    let account_name = {
        let service = lock_service(service);
        match service.display_name(account_id) {
            Ok(name) => name,
            Err(_) => return,
        }
    };
    events.emit(&CoreEvent::NewMail(NewMail {
        account_id: account_id.to_owned(),
        account_name,
        count: arrivals.len() as u32,
        messages: arrivals,
    }));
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
        let mut pop3 = json!({
            "host": "127.0.0.1",
            "port": port,
            "tls": "none",
            "username": "alice",
            "leaveOnServer": leave_on_server,
        });
        if let Some(days) = days {
            pop3["leaveOnServerDays"] = json!(days);
        }
        serde_json::from_value(json!({
            "requestId": Uuid::new_v4().to_string(),
            "config": {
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
            }
        }))
        .unwrap()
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
    struct Arrivals(Mutex<Vec<NewMail>>);

    impl EventSink for Arrivals {
        fn emit(&self, event: &CoreEvent) {
            if let CoreEvent::NewMail(mail) = event {
                self.0.lock().unwrap().push(mail.clone());
            }
        }
    }

    impl Arrivals {
        fn counted(&self) -> usize {
            self.0
                .lock()
                .unwrap()
                .iter()
                .map(|mail| mail.count as usize)
                .sum()
        }

        fn mails(&self) -> Vec<NewMail> {
            self.0.lock().unwrap().clone()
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
}
