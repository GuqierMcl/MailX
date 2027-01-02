//! Writes the user's read and starred changes, and the deletions they asked
//! for, back to the server.
//!
//! It runs beside the header sync on its own connection, never on the sync
//! connection: IMAP sync opens folders read-only (`EXAMINE`) and writing needs
//! `SELECT`; EWS uses its own HTTPS requests. Each follows the account's route and
//! credential trust like sync does, because it uses the same plan.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use chrono::Utc;

use crate::{
    AppError, ErrorCode,
    accounts::{AccountService, sync_plan::PlanError},
    diagnostics::{
        DiagnosticBackend, DiagnosticContext, DiagnosticEvent, DiagnosticSink, ImapDeletionCommand,
        ImapDeletionGiveBack, ImapLoginChannel,
    },
    imap::{ImapError, Session},
    storage::{
        Flag, PendingChange,
        deletions::{PendingDeletion, PendingFiles, TrashCopy, VerifiedFiles},
    },
};

mod ews;
mod graph;
pub(crate) mod move_worker;
pub(crate) mod proxy_moves;

enum WritePlan {
    Imap(crate::accounts::sync_plan::SyncPlan, u32),
    Ews(crate::accounts::sync_plan::EwsPlan),
    Graph(crate::accounts::sync_plan::GraphPlan),
}

/// Changes taken from the queue per round, matching the maximum UI batch
/// selection size while still bounding how long one connection is held.
const BATCH: usize = 500;
/// Maximum UIDs per `UID STORE` / `UID FETCH` command, and per deletion's
/// `UID MOVE` / `UID COPY` / `UID EXPUNGE`, and the share of RFC 2683's
/// ~1000-octet command-line budget the UID set may use. A non-contiguous set of
/// 10-digit UIDs spends 11 octets each, so for large mailboxes the byte budget
/// binds long before the count does. The count also keeps one copy or move
/// well inside the command timeout.
const STORE_CHUNK_UIDS: usize = 100;
const STORE_CHUNK_BYTES: usize = 800;
/// How many individual star rejections are needed on a folder without
/// `PERMANENTFLAGS` before deciding the folder cannot keep `\Flagged`.
const STAR_PROBE_LIMIT: usize = 2;
/// Waits before the first and later retries of a failed round.
const RETRY_BASE: Duration = Duration::from_secs(5);
const RETRY_CAP: Duration = Duration::from_secs(10 * 60);

/// What one write-back round reports to the host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteBackReport {
    /// Changes the server confirmed.
    pub sent: usize,
    /// Starred changes moved to "this device only" because their folder cannot
    /// keep the flag. Hosts show a notice when this is non-zero.
    pub local_only_stars: usize,
    /// Changes and deletions that stay queued and will be tried again.
    pub waiting: usize,
    /// Messages the server deleted (moved to Trash or expunged).
    pub deleted: usize,
    /// Deletions that could not be done and whose messages show again. Hosts
    /// tell the user when this is non-zero.
    pub deletions_given_back: usize,
    /// Messages the server moved to another folder.
    pub moved: usize,
    /// Moves that could not be done and whose messages show in their source
    /// folder again. Hosts tell the user when this is non-zero.
    pub moves_given_back: usize,
    pub moves_pending: usize,
    pub moves_unresolved: usize,
    /// When the next scheduled deletion or move falls due, counted from the
    /// end of this round. The worker wakes for it without a new user action.
    pub next_deletion_in: Option<Duration>,
    /// More eligible flag changes remain queued beyond this round's `BATCH`, so
    /// the worker should start another round immediately instead of sleeping.
    pub has_more: bool,
}

/// How a round ended, for the retry schedule.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RoundEnd {
    Done(WriteBackReport),
    /// Try again after the backoff for this many failures in a row.
    Retry(WriteBackReport),
    /// IMAP refused an OAuth login while the grant itself has not reported
    /// reauthorization required; retried with bounded backoff before stopping.
    OAuthRejected(WriteBackReport),
    /// Nothing can be done until the account changes (login rejected, trust
    /// lost, account gone).
    Blocked(WriteBackReport),
    /// Keep all pending changes; only explicit sync/settings recovery restarts.
    ProviderPolicy(WriteBackReport),
}

impl RoundEnd {
    pub(super) fn report(&self) -> &WriteBackReport {
        match self {
            Self::Done(r)
            | Self::Retry(r)
            | Self::Blocked(r)
            | Self::ProviderPolicy(r)
            | Self::OAuthRejected(r) => r,
        }
    }
}

fn backoff(failures: u32) -> Duration {
    RETRY_BASE
        .saturating_mul(1u32 << failures.min(7))
        .min(RETRY_CAP)
}

/// The store operations a round needs. The account service implements them; tests
/// supply a recorder, so the decisions below run without a database or network.
pub(crate) trait Queue: Send + Sync {
    fn current(&self, change: &PendingChange) -> bool;
    fn finish_many(&self, changes: &[PendingChange]) -> Result<usize, AppError>;
    fn retry_many(&self, changes: &[PendingChange]) -> Result<(), AppError>;
    fn unflaggable(&self, folder_id: &str, _changes: &[PendingChange]) -> Result<usize, AppError>;
    fn flaggable(&self, folder_id: &str) -> Result<(), AppError>;
    fn local_many(&self, _changes: &[PendingChange]) -> Result<(), AppError> {
        Ok(())
    }
}

/// Splits one `(flag, wanted)` group into `UID STORE` chunks whose UID set stays
/// inside the command-line budget.
fn store_chunks(changes: &[PendingChange]) -> Vec<&[PendingChange]> {
    uid_chunks(changes, |change| change.uid)
}

/// Splits `items` into chunks whose UID set stays inside the command-line
/// budget. The IMAP encoder compresses contiguous runs, so counting every UID
/// in full is an upper bound on the bytes sent.
fn uid_chunks<T>(items: &[T], uid: impl Fn(&T) -> u32) -> Vec<&[T]> {
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut bytes = 0usize;
    for (index, item) in items.iter().enumerate() {
        let digits = uid(item).to_string().len();
        // A comma only appears between UIDs, so the first one in a chunk is free.
        let separator = usize::from(index > start);
        if index > start
            && (index - start >= STORE_CHUNK_UIDS || bytes + digits + separator > STORE_CHUNK_BYTES)
        {
            chunks.push(&items[start..index]);
            start = index;
            bytes = digits;
        } else {
            bytes += digits + separator;
        }
    }
    if start < items.len() {
        chunks.push(&items[start..]);
    }
    chunks
}

/// Sends `changes` over `session`, one folder at a time, batching same-flag
/// operations into a single `UID STORE` per `(flag, wanted)` group.
pub(crate) async fn push_changes(
    session: &mut Session,
    queue: &dyn Queue,
    changes: Vec<PendingChange>,
) -> Result<WriteBackReport, ImapError> {
    let mut report = WriteBackReport::default();
    let mut by_folder: BTreeMap<(String, u32), Vec<PendingChange>> = BTreeMap::new();
    for change in changes {
        by_folder
            .entry((change.remote_name.clone(), change.uid_validity))
            .or_default()
            .push(change);
    }
    for ((remote_name, uid_validity), folder_changes) in by_folder {
        let mailbox = match session.select(&remote_name).await {
            Ok(mailbox) => mailbox,
            Err(error) if error.session_usable() => {
                // This folder answered no (gone, not permitted): leave its changes
                // queued and carry on with the others.
                queue.retry_many(&folder_changes).ok();
                report.waiting += folder_changes.len();
                continue;
            }
            Err(error) => return Err(error),
        };
        let folder_id = folder_changes[0].folder_id.clone();
        // The server reused the folder name for different mail: UIDs no longer
        // mean what they did, so nothing may be written here.
        if mailbox.uid_validity != uid_validity {
            queue.retry_many(&folder_changes).ok();
            report.waiting += folder_changes.len();
            continue;
        }
        let can_flag = mailbox.keeps(Flag::Flagged.imap());
        let stars: Vec<_> = folder_changes
            .iter()
            .filter(|c| c.flag == Flag::Flagged)
            .cloned()
            .collect();
        match can_flag {
            Some(false) => {
                report.local_only_stars += queue.unflaggable(&folder_id, &stars).unwrap_or(0)
            }
            Some(true) => {
                queue.flaggable(&folder_id).ok();
            }
            None => {}
        }
        let mut unsupported_response: Vec<PendingChange> = Vec::new();
        let mut remaining: Vec<PendingChange> = Vec::new();
        for change in folder_changes {
            if change.flag == Flag::Flagged && can_flag == Some(false) {
                continue;
            }
            if matches!(change.flag, Flag::Answered | Flag::Forwarded)
                && mailbox.keeps(change.flag.imap()) == Some(false)
            {
                unsupported_response.push(change);
                continue;
            }
            remaining.push(change);
        }
        if !unsupported_response.is_empty() {
            queue.local_many(&unsupported_response).ok();
        }
        if remaining.is_empty() {
            continue;
        }
        if mailbox.read_only {
            queue.retry_many(&remaining).ok();
            report.waiting += remaining.len();
            continue;
        }
        // Group by (flag, wanted) while preserving first-seen order.
        let mut groups: Vec<((Flag, bool), Vec<PendingChange>)> = Vec::new();
        for change in remaining {
            let key = (change.flag, change.wanted);
            if let Some((_, bucket)) = groups.iter_mut().find(|(existing, _)| *existing == key) {
                bucket.push(change);
            } else {
                groups.push((key, vec![change]));
            }
        }
        let mut star_supported = can_flag == Some(true);
        let mut folder_unflaggable = can_flag == Some(false);
        for ((flag, wanted), group) in groups {
            if flag == Flag::Flagged && folder_unflaggable {
                continue;
            }
            let mut group_done: Vec<PendingChange> = Vec::new();
            let mut group_unconfirmed: Vec<PendingChange> = Vec::new();
            for chunk in store_chunks(&group) {
                if flag == Flag::Flagged && folder_unflaggable {
                    break;
                }
                let active: Vec<_> = chunk.iter().filter(|c| queue.current(c)).cloned().collect();
                let chunk = active.as_slice();
                if chunk.is_empty() {
                    continue;
                }
                let uids: Vec<u32> = chunk.iter().map(|c| c.uid).collect();
                match session.store_flags(&uids, flag.imap(), wanted).await {
                    Ok(confirmed) => {
                        if flag == Flag::Flagged && !confirmed.is_empty() && !star_supported {
                            star_supported = true;
                            queue.flaggable(&folder_id).ok();
                        }
                        for change in chunk {
                            if confirmed.contains(&change.uid) {
                                group_done.push(change.clone());
                            } else {
                                group_unconfirmed.push(change.clone());
                            }
                        }
                    }
                    Err(ImapError::Rejected)
                        if chunk.len() == 1 && matches!(flag, Flag::Answered | Flag::Forwarded) =>
                    {
                        // Server refused `\Answered` or `$Forwarded`: keep locally
                        // without retrying forever or showing the star-only warning.
                        queue.local_many(chunk).ok();
                    }
                    Err(ImapError::Rejected)
                        if chunk.len() == 1
                            && flag == Flag::Flagged
                            && can_flag.is_none()
                            && !star_supported =>
                    {
                        // The server never said whether it keeps stars and now refuses
                        // one: treat that as "cannot", once, instead of retrying forever.
                        folder_unflaggable = true;
                        report.local_only_stars +=
                            queue.unflaggable(&folder_id, &stars).unwrap_or(0);
                    }
                    Err(ImapError::Rejected) if chunk.len() > 1 => {
                        // One UID in the batch may have been rejected while others
                        // can still succeed: fall back to per-UID STORE. When the
                        // folder's star support is unknown, probe up to
                        // `STAR_PROBE_LIMIT` UIDs before deciding it is unflaggable.
                        let mut chunk_unconfirmed: Vec<PendingChange> = Vec::new();
                        let mut rejected_star_probes = 0usize;
                        for change in chunk {
                            if !queue.current(change) {
                                continue;
                            }
                            match session
                                .store_flag(change.uid, flag.imap(), change.wanted)
                                .await
                            {
                                Ok(_) => {
                                    if flag == Flag::Flagged && !star_supported {
                                        star_supported = true;
                                        queue.flaggable(&folder_id).ok();
                                    }
                                    group_done.push(change.clone());
                                }
                                Err(ImapError::Rejected)
                                    if matches!(flag, Flag::Answered | Flag::Forwarded) =>
                                {
                                    queue.local_many(std::slice::from_ref(change)).ok();
                                }
                                Err(ImapError::Rejected)
                                    if flag == Flag::Flagged
                                        && can_flag.is_none()
                                        && !star_supported =>
                                {
                                    rejected_star_probes += 1;
                                    chunk_unconfirmed.push(change.clone());
                                    if rejected_star_probes >= STAR_PROBE_LIMIT.min(chunk.len()) {
                                        folder_unflaggable = true;
                                        chunk_unconfirmed.clear();
                                        report.local_only_stars +=
                                            queue.unflaggable(&folder_id, &stars).unwrap_or(0);
                                        break;
                                    }
                                }
                                Err(error) if error.session_usable() => {
                                    chunk_unconfirmed.push(change.clone());
                                }
                                Err(error) => {
                                    if !group_done.is_empty() {
                                        queue.finish_many(&group_done).ok();
                                    }
                                    group_unconfirmed.extend(chunk_unconfirmed);
                                    if !group_unconfirmed.is_empty() {
                                        queue.retry_many(&group_unconfirmed).ok();
                                    }
                                    return Err(error);
                                }
                            }
                        }
                        if !(flag == Flag::Flagged && folder_unflaggable) {
                            group_unconfirmed.extend(chunk_unconfirmed);
                        }
                    }
                    Err(error) if error.session_usable() => {
                        group_unconfirmed.extend_from_slice(chunk);
                    }
                    Err(error) => {
                        if !group_done.is_empty() {
                            queue.finish_many(&group_done).ok();
                        }
                        if !group_unconfirmed.is_empty() {
                            queue.retry_many(&group_unconfirmed).ok();
                        }
                        return Err(error);
                    }
                }
            }
            if !group_done.is_empty() {
                match queue.finish_many(&group_done) {
                    Ok(applied) => report.sent += applied,
                    Err(_) => report.waiting += group_done.len(),
                }
            }
            let retry_stars_abandoned = flag == Flag::Flagged && folder_unflaggable;
            if !group_unconfirmed.is_empty() && !retry_stars_abandoned {
                queue.retry_many(&group_unconfirmed).ok();
                report.waiting += group_unconfirmed.len();
            }
        }
    }
    Ok(report)
}

impl Queue for Mutex<AccountService> {
    fn current(&self, change: &PendingChange) -> bool {
        crate::accounts::lock_service(self)
            .flag_change_current(change)
            .unwrap_or(false)
    }
    fn finish_many(&self, changes: &[PendingChange]) -> Result<usize, AppError> {
        crate::accounts::lock_service(self).finish_flag_changes(changes)
    }

    fn retry_many(&self, changes: &[PendingChange]) -> Result<(), AppError> {
        crate::accounts::lock_service(self).retry_flag_changes(changes)
    }

    fn unflaggable(&self, _folder_id: &str, changes: &[PendingChange]) -> Result<usize, AppError> {
        crate::accounts::lock_service(self).mark_folder_unflaggable(changes)
    }

    fn flaggable(&self, folder_id: &str) -> Result<(), AppError> {
        crate::accounts::lock_service(self).mark_folder_flaggable(folder_id)
    }

    fn local_many(&self, changes: &[PendingChange]) -> Result<(), AppError> {
        crate::accounts::lock_service(self)
            .mark_flag_changes_local(changes)
            .map(|_| ())
    }
}

impl WriteBackReport {
    /// Whether the host has anything to hear about this round.
    pub(crate) fn has_news(&self) -> bool {
        self.sent > 0
            || self.local_only_stars > 0
            || self.deleted > 0
            || self.deletions_given_back > 0
            || self.moved > 0
            || self.moves_given_back > 0
            || self.moves_pending > 0
            || self.moves_unresolved > 0
    }
}

/// The store operations deleting needs, split from [`Queue`] the same way.
pub(crate) trait DeletionQueue: Send + Sync {
    fn dispatch_files(&self, ids: &[String]) -> Result<Option<PendingFiles>, AppError>;
    fn authorized(&self, ids: &[String], verified: &VerifiedFiles) -> Result<(), AppError>;
    /// The server confirmed; the messages become tombstones.
    fn deleted(&self, message_ids: &[String]) -> Result<(), AppError>;
    /// The server refused this time. Returns how many were given back for
    /// having failed too often.
    fn deletion_failed(&self, message_ids: &[String]) -> Result<u32, AppError>;
    /// The server can never do it; give the messages back now.
    fn deletion_impossible(&self, message_ids: &[String]) -> Result<(), AppError>;
    /// Records how far copying the messages into Trash got.
    fn trash_copy(&self, message_ids: &[String], state: TrashCopy) -> Result<(), AppError>;
    /// A command went out but the connection broke before its answer; counts
    /// as a try without giving anything back yet.
    fn deletion_interrupted(&self, message_ids: &[String]) -> Result<(), AppError>;
}

/// A worker only owns the batches it claimed. Recheck before sending a
/// command and again under the same service lock as its acknowledgement.
struct ClaimedDeletions<'a> {
    service: &'a Mutex<AccountService>,
    batches: BTreeMap<String, String>,
}

impl<'a> ClaimedDeletions<'a> {
    fn new(service: &'a Mutex<AccountService>, rows: &[PendingDeletion]) -> Self {
        Self {
            service,
            batches: rows
                .iter()
                .map(|row| (row.message_id.clone(), row.batch_id.clone()))
                .collect(),
        }
    }
    fn checked(
        &self,
        ids: &[String],
    ) -> Result<std::sync::MutexGuard<'_, AccountService>, AppError> {
        self.check_proof(ids, None)
    }
    fn check_proof(
        &self,
        ids: &[String],
        verified: Option<&VerifiedFiles>,
    ) -> Result<std::sync::MutexGuard<'_, AccountService>, AppError> {
        let service = crate::accounts::lock_service(self.service);
        for id in ids {
            let batch = self
                .batches
                .get(id)
                .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
            if !service.storage().deletion_authorized(id, batch, verified)? {
                return Err(AppError::new(ErrorCode::Conflict));
            }
        }
        Ok(service)
    }
}

impl DeletionQueue for ClaimedDeletions<'_> {
    fn dispatch_files(&self, ids: &[String]) -> Result<Option<PendingFiles>, AppError> {
        self.checked(ids)?.storage().dispatch_files(ids)
    }
    fn authorized(&self, ids: &[String], verified: &VerifiedFiles) -> Result<(), AppError> {
        self.check_proof(ids, Some(verified)).map(drop)
    }
    fn deleted(&self, message_ids: &[String]) -> Result<(), AppError> {
        self.checked(message_ids)?.finish_deletions(message_ids)
    }

    fn deletion_failed(&self, message_ids: &[String]) -> Result<u32, AppError> {
        self.checked(message_ids)?
            .deletion_attempt_failed(message_ids)
    }

    fn deletion_impossible(&self, message_ids: &[String]) -> Result<(), AppError> {
        self.checked(message_ids)?.abandon_deletions(message_ids)
    }

    fn trash_copy(&self, message_ids: &[String], state: TrashCopy) -> Result<(), AppError> {
        self.checked(message_ids)?
            .note_trash_copy(message_ids, state)
    }

    fn deletion_interrupted(&self, message_ids: &[String]) -> Result<(), AppError> {
        self.checked(message_ids)?.deletion_interrupted(message_ids)
    }
}

async fn verify_dispatch(
    queue: &dyn DeletionQueue,
    ids: &[String],
) -> Result<VerifiedFiles, AppError> {
    let Some(files) = queue.dispatch_files(ids)? else {
        return Ok(VerifiedFiles::default());
    };
    tokio::task::spawn_blocking(move || files.verify())
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
}

async fn authorized(queue: &dyn DeletionQueue, ids: &[String]) -> Result<(), AppError> {
    let verified = verify_dispatch(queue, ids).await?;
    queue.authorized(ids, &verified)
}

fn deletion_refused(queue: &dyn DeletionQueue, ids: &[String], report: &mut WriteBackReport) {
    // A store error leaves the rows claimed; the next round tries again.
    let given_back = queue.deletion_failed(ids).unwrap_or(0) as usize;
    report.deletions_given_back += given_back;
    report.waiting += ids.len().saturating_sub(given_back);
}

fn deletion_impossible(queue: &dyn DeletionQueue, ids: &[String], report: &mut WriteBackReport) {
    match queue.deletion_impossible(ids) {
        Ok(()) => report.deletions_given_back += ids.len(),
        Err(_) => report.waiting += ids.len(),
    }
}

/// What a deletion still needs on the server. Ordered so that originals whose
/// copy already landed are removed before anything new is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum DeleteStep<'a> {
    /// `\Deleted` and `UID EXPUNGE`: deleting for good, or the original left
    /// behind once its copy is in Trash.
    Remove,
    /// `UID MOVE` into Trash.
    Move(&'a str),
    /// `UID COPY` into Trash, then [`DeleteStep::Remove`].
    Copy(&'a str),
}

/// The step `deletion` needs on a server with these capabilities, or `None`
/// when it has to be given back.
fn delete_step<'a>(
    deletion: &PendingDeletion,
    trash: Option<&'a str>,
    moves: bool,
    expunges: bool,
) -> Option<DeleteStep<'a>> {
    match (trash, deletion.trash_copy) {
        // The copy may be in Trash already; never send it a second time.
        (Some(_), TrashCopy::Sent) => None,
        // A plain EXPUNGE would also take what other clients marked
        // `\Deleted`, so removing needs `UIDPLUS`.
        (None, _) | (Some(_), TrashCopy::Landed) => expunges.then_some(DeleteStep::Remove),
        (Some(trash), TrashCopy::NotSent) if moves => Some(DeleteStep::Move(trash)),
        (Some(trash), TrashCopy::NotSent) => expunges.then_some(DeleteStep::Copy(trash)),
    }
}

/// Reports deletion write-back trouble to the host's diagnostics log: the
/// client's own command, counts and an outcome class, never folder names,
/// UIDs or server text.
pub(crate) struct DeletionDiagnostics {
    sink: DiagnosticSink,
    context: DiagnosticContext,
}

impl DeletionDiagnostics {
    pub(crate) fn new(sink: DiagnosticSink, account_id: &str) -> Self {
        Self {
            sink,
            context: super::diagnostics::round_context(account_id, DiagnosticBackend::Imap),
        }
    }
}

/// One round's diagnostics together with what the server announced.
struct DeletionLog<'a> {
    diagnostics: Option<&'a DeletionDiagnostics>,
    move_advertised: bool,
    uidplus_advertised: bool,
}

impl DeletionLog<'_> {
    fn failure(&self, command: ImapDeletionCommand, error: &ImapError, rows: &[&PendingDeletion]) {
        if let Some(diagnostics) = self.diagnostics {
            (diagnostics.sink)(DiagnosticEvent::ImapDeletionFailure {
                context: diagnostics.context,
                command,
                outcome: error.diagnostic_outcome(),
                messages: rows.len(),
                attempt: rows
                    .iter()
                    .map(|d| d.attempts)
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1),
                move_advertised: self.move_advertised,
                uidplus_advertised: self.uidplus_advertised,
            });
        }
    }

    fn given_back(&self, reason: ImapDeletionGiveBack, messages: usize) {
        if let Some(diagnostics) = self.diagnostics {
            (diagnostics.sink)(DiagnosticEvent::ImapDeletionGivenBack {
                context: diagnostics.context,
                reason,
                messages,
                move_advertised: self.move_advertised,
                uidplus_advertised: self.uidplus_advertised,
            });
        }
    }
}

/// A deletion command that failed, named for diagnostics.
struct Failed {
    command: ImapDeletionCommand,
    error: ImapError,
}

fn failed(command: ImapDeletionCommand) -> impl FnOnce(ImapError) -> Failed {
    move |error| Failed { command, error }
}

async fn remove_originals(session: &mut Session, uids: &[u32]) -> Result<(), Failed> {
    session
        .mark_deleted(uids)
        .await
        .map_err(failed(ImapDeletionCommand::UidStore))?;
    session
        .uid_expunge(uids)
        .await
        .map_err(failed(ImapDeletionCommand::UidExpunge))
}

/// Runs `step` for one chunk of the selected folder. `Ok(true)` means the
/// server confirmed; `Ok(false)` that nothing was sent because the copy's
/// progress could not be stored first. An error on a usable session is a
/// refusal; any other error left the outcome unknown.
async fn delete_chunk(
    session: &mut Session,
    queue: &dyn DeletionQueue,
    step: DeleteStep<'_>,
    ids: &[String],
    uids: &[u32],
) -> Result<bool, Failed> {
    if authorized(queue, ids).await.is_err() {
        return Ok(false);
    }
    let result = match step {
        DeleteStep::Remove => remove_originals(session, uids).await,
        DeleteStep::Move(trash) => session
            .uid_move(uids, trash)
            .await
            .map(|_| ())
            .map_err(failed(ImapDeletionCommand::UidMove)),
        DeleteStep::Copy(trash) => {
            // Stored before sending: if the answer is lost to a broken
            // connection or a quit, the next claim gives these messages back
            // instead of copying them into Trash a second time.
            if queue.trash_copy(ids, TrashCopy::Sent).is_err() {
                return Ok(false);
            }
            match session.uid_copy(uids, trash).await {
                Ok(_) => {}
                Err(ImapError::Rejected) => {
                    // A tagged NO or BAD leaves Trash as it was (RFC 3501
                    // 6.4.7), so a later round may send it again. Unstored,
                    // the rows stay `Sent` and are given back instead.
                    let _ = queue.trash_copy(ids, TrashCopy::NotSent);
                    return Err(failed(ImapDeletionCommand::UidCopy)(ImapError::Rejected));
                }
                // Anything else may have followed a copy that landed: the rows
                // stay `Sent`.
                Err(error) => return Err(failed(ImapDeletionCommand::UidCopy)(error)),
            }
            // Unstored, the rows stay `Sent` and a failed removal gives them
            // back later; the copy in Trash is then still the only one.
            let _ = queue.trash_copy(ids, TrashCopy::Landed);
            if authorized(queue, ids).await.is_err() {
                return Ok(false);
            }
            remove_originals(session, uids).await
        }
    };
    match result {
        Ok(()) => Ok(true),
        Err(failure) if failure.error.session_usable() => Err(failure),
        Err(failure) => {
            // Repeating a move or a removal is harmless, but a server that
            // keeps dropping the connection must not hide these for ever.
            let _ = queue.deletion_interrupted(ids);
            Err(failure)
        }
    }
}

/// Carries out `deletions` over `session`, one source folder and target at a
/// time, in chunks that keep every command short.
///
/// Moving to Trash uses `UID MOVE` when the server has it, otherwise `UID COPY`,
/// `\Deleted` and `UID EXPUNGE`. Deleting for good is `\Deleted` plus
/// `UID EXPUNGE`. A plain `EXPUNGE` is never sent: it would also remove what
/// other clients marked `\Deleted`, so a server without `UIDPLUS` (and, for
/// Trash, without `MOVE`) gets the messages given back instead.
///
/// A copy into Trash is sent at most once: its progress ([`TrashCopy`]) is
/// stored around the `UID COPY`, so a retry after it landed only removes the
/// original, and one whose answer never came is given back.
///
/// Every failed command and every deletion given back without asking the
/// server is reported to `diagnostics`, if given.
pub(crate) async fn push_deletions(
    session: &mut Session,
    queue: &dyn DeletionQueue,
    deletions: Vec<PendingDeletion>,
    diagnostics: Option<&DeletionDiagnostics>,
) -> Result<WriteBackReport, ImapError> {
    let mut report = WriteBackReport::default();
    let moves = session.supports("MOVE");
    let expunges = session.supports("UIDPLUS");
    let log = DeletionLog {
        diagnostics,
        move_advertised: moves,
        uidplus_advertised: expunges,
    };
    type Group = (String, u32, Option<String>);
    let mut groups: BTreeMap<Group, Vec<PendingDeletion>> = BTreeMap::new();
    for deletion in deletions {
        groups
            .entry((
                deletion.folder_remote_name.clone(),
                deletion.uid_validity,
                deletion.target_remote_name.clone(),
            ))
            .or_default()
            .push(deletion);
    }
    for ((remote_name, uid_validity, target), group) in groups {
        let mut steps: BTreeMap<DeleteStep<'_>, Vec<PendingDeletion>> = BTreeMap::new();
        let mut unsupported = Vec::new();
        let mut unconfirmed = Vec::new();
        for deletion in group {
            match delete_step(&deletion, target.as_deref(), moves, expunges) {
                Some(step) => steps.entry(step).or_default().push(deletion),
                None if target.is_some() && deletion.trash_copy == TrashCopy::Sent => {
                    unconfirmed.push(deletion.message_id);
                }
                None => unsupported.push(deletion.message_id),
            }
        }
        for (reason, ids) in [
            (ImapDeletionGiveBack::Unsupported, unsupported),
            (ImapDeletionGiveBack::CopyUnconfirmed, unconfirmed),
        ] {
            if !ids.is_empty() {
                log.given_back(reason, ids.len());
                deletion_impossible(queue, &ids, &mut report);
            }
        }
        if steps.is_empty() {
            continue;
        }
        let ids: Vec<String> = steps
            .values()
            .flatten()
            .map(|d| d.message_id.clone())
            .collect();
        let mailbox = match session.select(&remote_name).await {
            Ok(mailbox) => mailbox,
            Err(error) => {
                let rows: Vec<&PendingDeletion> = steps.values().flatten().collect();
                log.failure(ImapDeletionCommand::Select, &error, &rows);
                if !error.session_usable() {
                    return Err(error);
                }
                deletion_refused(queue, &ids, &mut report);
                continue;
            }
        };
        if mailbox.uid_validity != uid_validity {
            // The UIDs belong to an older generation of this folder; acting on
            // them could hit different messages.
            log.given_back(ImapDeletionGiveBack::UidValidityChanged, ids.len());
            deletion_impossible(queue, &ids, &mut report);
            continue;
        }
        if mailbox.read_only {
            deletion_refused(queue, &ids, &mut report);
            continue;
        }
        for (step, rows) in &steps {
            for chunk in uid_chunks(rows, |deletion| deletion.uid) {
                let ids: Vec<String> = chunk.iter().map(|d| d.message_id.clone()).collect();
                let uids: Vec<u32> = chunk.iter().map(|d| d.uid).collect();
                match delete_chunk(session, queue, *step, &ids, &uids).await {
                    Ok(true) => match queue.deleted(&ids) {
                        Ok(()) => report.deleted += ids.len(),
                        // The server is done; a later round finds the UIDs
                        // gone and the header sync turns them into tombstones
                        // anyway.
                        Err(_) => report.waiting += ids.len(),
                    },
                    Ok(false) => report.waiting += ids.len(),
                    Err(failure) => {
                        let rows: Vec<&PendingDeletion> = chunk.iter().collect();
                        log.failure(failure.command, &failure.error, &rows);
                        if !failure.error.session_usable() {
                            return Err(failure.error);
                        }
                        deletion_refused(queue, &ids, &mut report);
                    }
                }
            }
        }
    }
    Ok(report)
}

fn failed_round(error: ImapError, waiting: usize, mut report: WriteBackReport) -> RoundEnd {
    report.waiting += waiting;
    match error {
        ImapError::ProviderPolicy => RoundEnd::ProviderPolicy(report),
        ImapError::Authentication(_) | ImapError::SignInRequired => RoundEnd::Blocked(report),
        ImapError::OAuthRejected => RoundEnd::OAuthRejected(report),
        _ => RoundEnd::Retry(report),
    }
}

impl WriteBackReport {
    fn add_moves(&mut self, moves: move_worker::MoveReport) {
        self.moved += moves.moved;
        self.moves_given_back += moves.given_back;
        self.moves_pending += moves.pending;
        self.moves_unresolved += moves.unresolved;
        self.waiting += moves.waiting;
    }
}

/// Runs one round for an account: read the queue, connect, push.
pub(crate) async fn run_round(service: &Arc<Mutex<AccountService>>, account_id: &str) -> RoundEnd {
    let id = account_id.to_owned();
    let service_for_read = service.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        let now = Utc::now();
        let files = crate::accounts::lock_service(&service_for_read)
            .storage()
            .due_files(&id, now);
        let verified = files.and_then(PendingFiles::verify);
        let mut service = crate::accounts::lock_service(&service_for_read);
        // Each queue commits independently. A later failure must not hide
        // an earlier handoff from the host or lose its sync wake.
        let mut report = WriteBackReport::default();
        let work = (|| {
            // Local-only backends never build an IMAP/EWS plan; consume their due
            // deletion queue here, before any server claim can abandon a
            // cursorless row.
            let verified = verified?;
            let backend = service.account_backend(&id)?;
            let capabilities = service.account_capabilities(&id)?;
            let local = service
                .storage_mut()
                .execute_local_deletions_verified(&id, now, &verified)?;
            report.deleted = (local.deleted + local.moved_to_trash) as usize;
            report.deletions_given_back = local.abandoned as usize;
            // POP3 owns its own serial round: its deletions are issued there, in
            // the one session that can resolve a UIDL to a message number. It
            // must never reach for an IMAP plan, claim a move a POP3 server cannot
            // do, or hold a second connection beside the sync worker.
            if backend == crate::accounts::backend::MailBackend::Pop3 {
                return Ok::<_, AppError>((Vec::new(), Vec::new(), Vec::new(), None));
            }
            let mut changes: Vec<PendingChange> = if capabilities.supports_flag_writeback {
                service.pending_flag_changes(&id, BATCH + 1)?
            } else {
                Vec::new()
            };
            report.has_more = changes.len() > BATCH;
            changes.truncate(BATCH);
            let (moves, moves_given_back, moves_unresolved) = if capabilities.supports_server_move {
                service.claim_due_moves(&id, now)?
            } else {
                (Vec::new(), 0, 0)
            };
            report.moves_given_back = moves_given_back as usize;
            report.moves_unresolved = moves_unresolved as usize;
            let (deletions, given_back) = if capabilities.supports_server_delete {
                service
                    .storage_mut()
                    .claim_due_deletions_verified(&id, now, &verified)?
            } else {
                (Vec::new(), 0)
            };
            report.deletions_given_back += given_back as usize;
            let plan = (capabilities.supports_sync
                && (!changes.is_empty() || !deletions.is_empty() || !moves.is_empty()))
            .then(|| {
                if let Some(plan) = service.ews_plan(&id)? {
                    Ok(WritePlan::Ews(plan))
                } else if let Some(plan) = service.graph_plan(&id)? {
                    Ok(WritePlan::Graph(plan))
                } else {
                    service.sync_plan(&id).and_then(|plan| {
                        let identity = service.sync_identity(&id).map_err(PlanError::Account)?;
                        Ok(WritePlan::Imap(plan, identity.revision))
                    })
                }
            });
            Ok((changes, moves, deletions, plan))
        })();
        (report, work)
    })
    .await;
    let Ok((mut report, work)) = prepared else {
        return RoundEnd::Retry(WriteBackReport::default());
    };
    let (changes, moves, deletions, plan) = match work {
        Ok(work) => work,
        Err(error) if error.code == ErrorCode::NotFound => return RoundEnd::Blocked(report),
        Err(_) => return RoundEnd::Retry(report),
    };
    let Some(plan) = plan else {
        report.next_deletion_in = next_deletion_in(service, account_id).await;
        // Nothing was sent, so a backlog is not being drained: leaving
        // `has_more` set would make the worker spin without a wait.
        report.has_more = false;
        return RoundEnd::Done(report);
    };
    let plan = match plan {
        Ok(plan) => plan,
        // Credentials are not trusted, missing or the account is gone: waiting
        // does not help, and retrying could lock the account.
        Err(PlanError::Account(error)) if error.code != ErrorCode::NotFound => {
            return RoundEnd::Retry(report);
        }
        Err(_) => return RoundEnd::Blocked(report),
    };
    let (plan, revision) = match plan {
        WritePlan::Ews(plan) => {
            return ews::run(service, account_id, plan, changes, moves, deletions, report).await;
        }
        WritePlan::Graph(plan) => {
            return graph::run(service, account_id, plan, changes, moves, deletions, report).await;
        }
        WritePlan::Imap(plan, revision) => (plan, revision),
    };
    let queued = changes.len() + deletions.len() + moves.len();
    let sink = crate::accounts::lock_service(service.as_ref())
        .diagnostics
        .get();
    let diagnostics = if deletions.is_empty() {
        None
    } else {
        sink.clone()
            .map(|sink| DeletionDiagnostics::new(sink, account_id))
    };
    let opened =
        super::diagnostics::open_session(&plan, ImapLoginChannel::WriteBack, sink.clone()).await;
    let mut session = match opened {
        Ok(session) => session,
        Err(error) => return failed_round(error, queued, report),
    };
    if let Some(cap) = session.identity_capability() {
        let ids: Vec<_> = moves
            .iter()
            .filter(|m| m.progress.step == crate::storage::moves::journal::Step::Unsent)
            .map(|m| m.message_id.as_str())
            .chain(changes.iter().map(|c| c.message_id.as_str()))
            .chain(deletions.iter().map(|d| d.message_id.as_str()))
            .collect();
        let repairs = crate::accounts::lock_service(service)
            .storage()
            .priority_identities(account_id, &plan.mailbox_source_id, revision, &ids, cap);
        let Ok(repairs) = repairs else {
            return RoundEnd::Retry(report);
        };
        if let Err(error) = repair_selected(&mut session, service, revision, repairs).await {
            if !session.identity_disabled || !matches!(error, ImapError::Protocol(_)) {
                return failed_round(error, queued, report);
            }
            drop(session);
            session =
                match super::diagnostics::open_session(&plan, ImapLoginChannel::WriteBack, sink)
                    .await
                {
                    Ok(mut fresh) => {
                        fresh.identity_disabled = true;
                        fresh
                    }
                    Err(error) => return failed_round(error, queued, report),
                };
        }
    }
    // Flags first: a message about to leave its folder should still get the
    // read state the user gave it, since Trash keeps it. Moves before
    // deletions, which cannot pick a message that is moving.
    let result = async {
        let flags = push_changes(&mut session, service.as_ref(), changes).await?;
        report.sent += flags.sent;
        report.local_only_stars += flags.local_only_stars;
        report.waiting += flags.waiting;
        let mut moved = move_worker::MoveReport::default();
        let result =
            move_worker::push_moves(&mut session, service.as_ref(), moves, &mut moved).await;
        report.add_moves(moved);
        result?;
        let claimed = ClaimedDeletions::new(service, &deletions);
        push_deletions(&mut session, &claimed, deletions, diagnostics.as_ref()).await
    }
    .await;
    let _ = session.logout().await;
    match result {
        Ok(deleted) => {
            report.waiting += deleted.waiting;
            report.deleted += deleted.deleted;
            report.deletions_given_back += deleted.deletions_given_back;
            report.next_deletion_in = next_deletion_in(service, account_id).await;
            if report.waiting > 0 {
                RoundEnd::Retry(report)
            } else {
                RoundEnd::Done(report)
            }
        }
        Err(error) => failed_round(error, 0, report),
    }
}

async fn repair_selected(
    session: &mut Session,
    service: &Mutex<AccountService>,
    revision: u32,
    repairs: Vec<crate::storage::messages::provider::RepairTarget>,
) -> Result<(), ImapError> {
    for group in repairs {
        if session.identity_disabled {
            break;
        }
        match session.examine(&group.remote_name).await {
            Ok(info) if info.uid_validity == group.target.uid_validity => (),
            Ok(_) => continue,
            Err(error) if error.session_usable() => continue,
            Err(error) => return Err(error),
        }
        let uids = group.positions.keys().copied().collect::<Vec<_>>();
        for chunk in uids.chunks(32) {
            let values = session.fetch_provider_ids(chunk).await?;
            if !values.is_empty() {
                crate::accounts::lock_service(service)
                    .storage_mut()
                    .save_provider_ids(&group.target, revision, &group.positions, &values)
                    .map_err(|_| ImapError::Mailbox("could not retain provider evidence".into()))?;
            }
        }
    }
    Ok(())
}

/// How long until the account's next not-yet-started deletion is due.
async fn next_deletion_in(
    service: &Arc<Mutex<AccountService>>,
    account_id: &str,
) -> Option<Duration> {
    let service = service.clone();
    let id = account_id.to_owned();
    let due = tokio::task::spawn_blocking(move || {
        let service = crate::accounts::lock_service(&service);
        let deletion = service.next_deletion_due(&id).ok()?;
        let moving = service.next_move_due(&id).ok()?;
        deletion.into_iter().chain(moving).min()
    })
    .await
    .ok()??;
    Some((due - Utc::now()).to_std().unwrap_or(Duration::ZERO))
}

pub(crate) fn retry_delay(failures: u32) -> Duration {
    backoff(failures)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imap::{ImapError, test_writable_session, test_writable_session_with};
    use std::sync::Mutex;

    #[test]
    fn later_failure_preserves_every_committed_move_outcome() {
        for error in [
            ImapError::ServerBusy,
            ImapError::ProviderPolicy,
            ImapError::SignInRequired,
            ImapError::OAuthRejected,
        ] {
            let prior = WriteBackReport {
                moved: 1,
                moves_given_back: 2,
                moves_pending: 3,
                moves_unresolved: 4,
                waiting: 1,
                ..Default::default()
            };
            let end = failed_round(error, 2, prior.clone());
            assert!(end.report().has_news());
            assert_eq!(
                end.report(),
                &WriteBackReport {
                    waiting: 3,
                    ..prior
                }
            );
        }
    }

    /// Worst case the IMAP encoder could send: every UID in full, comma joined.
    fn set_bytes(chunk: &[PendingChange]) -> usize {
        chunk
            .iter()
            .map(|change| change.uid.to_string().len())
            .sum::<usize>()
            + chunk.len().saturating_sub(1)
    }

    #[test]
    fn store_chunks_keep_long_uid_sets_inside_the_command_line_budget() {
        // Ten-digit, non-contiguous UIDs: the byte budget, not the count, binds.
        let changes: Vec<PendingChange> = (1_000_000_000u32..1_000_000_250)
            .map(|uid| change(uid, Flag::Seen, true))
            .collect();
        let chunks = store_chunks(&changes);
        assert_eq!(
            chunks.iter().map(|chunk| chunk.len()).sum::<usize>(),
            changes.len()
        );
        assert!(chunks.len() > 2, "the byte budget should split this group");
        for chunk in &chunks {
            assert!(chunk.len() <= STORE_CHUNK_UIDS);
            assert!(
                set_bytes(chunk) <= STORE_CHUNK_BYTES,
                "{} bytes in one UID set",
                set_bytes(chunk)
            );
        }
    }

    #[test]
    fn store_chunks_keep_short_uids_count_grouped_and_never_split_a_single_change() {
        let changes: Vec<PendingChange> =
            (1..=250).map(|uid| change(uid, Flag::Seen, true)).collect();
        let chunks = store_chunks(&changes);
        assert_eq!(
            chunks.iter().map(|chunk| chunk.len()).collect::<Vec<_>>(),
            vec![STORE_CHUNK_UIDS, STORE_CHUNK_UIDS, 50]
        );
        assert!(store_chunks(&changes[..1])[0].len() == 1);
        assert!(store_chunks(&[]).is_empty());
    }

    #[derive(Default)]
    struct Recorder {
        calls: Mutex<Vec<String>>,
        unflaggable_moves: usize,
    }

    impl Recorder {
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl Queue for Recorder {
        fn current(&self, _: &PendingChange) -> bool {
            true
        }
        fn finish_many(&self, changes: &[PendingChange]) -> Result<usize, AppError> {
            let mut calls = self.calls.lock().unwrap();
            for change in changes {
                calls.push(format!("finish {} {:?}", change.uid, change.flag));
            }
            Ok(changes.len())
        }
        fn retry_many(&self, changes: &[PendingChange]) -> Result<(), AppError> {
            let mut calls = self.calls.lock().unwrap();
            for change in changes {
                calls.push(format!("retry {} {:?}", change.uid, change.flag));
            }
            Ok(())
        }
        fn unflaggable(
            &self,
            folder_id: &str,
            _changes: &[PendingChange],
        ) -> Result<usize, AppError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("unflaggable {folder_id}"));
            Ok(self.unflaggable_moves)
        }
        fn flaggable(&self, folder_id: &str) -> Result<(), AppError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("flaggable {folder_id}"));
            Ok(())
        }
        fn local_many(&self, changes: &[PendingChange]) -> Result<(), AppError> {
            let mut calls = self.calls.lock().unwrap();
            for change in changes {
                calls.push(format!("local {} {:?}", change.uid, change.flag));
            }
            Ok(())
        }
    }

    fn change(uid: u32, flag: Flag, wanted: bool) -> PendingChange {
        PendingChange {
            message_id: format!("message-{uid}"),
            account_id: "account".into(),
            mailbox_source_id: "source".into(),
            folder_id: "folder".into(),
            remote_name: "INBOX".into(),
            uid_validity: 9,
            uid,
            flag,
            wanted,
            attempts: 0,
            folder_can_flag: None,
            operation_version: 1,
            position_version: 0,
            account_revision: 1,
        }
    }

    fn select(permanent: &str, validity: u32, mode: &str) -> (String, String) {
        (
            "SELECT \"INBOX\"".into(),
            format!(
                "* 3 EXISTS\r\n* OK [PERMANENTFLAGS ({permanent})] x\r\n* OK [UIDVALIDITY {validity}] x\r\n{{tag}} OK [{mode}] done\r\n"
            ),
        )
    }

    fn stored(uid: u32, verb: &str, flag: &str, now: &str) -> (String, String) {
        (
            format!("UID STORE {uid} {verb}FLAGS ({flag})"),
            format!("* 1 FETCH (UID {uid} FLAGS ({now}))\r\n{{tag}} OK stored\r\n"),
        )
    }

    #[test]
    fn retries_back_off_but_never_exceed_the_cap() {
        let waits: Vec<_> = (0..12)
            .map(|failures| retry_delay(failures).as_secs())
            .collect();
        assert_eq!(&waits[..4], [5, 10, 20, 40]);
        assert!(waits.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(*waits.last().unwrap(), RETRY_CAP.as_secs());
    }

    #[tokio::test]
    async fn a_server_that_keeps_both_flags_gets_every_change_and_confirms_each() {
        let (mut session, server) = test_writable_session(vec![
            select("\\Deleted \\Seen \\Flagged \\*", 9, "READ-WRITE"),
            stored(1, "+", "\\Seen", "\\Seen"),
            stored(2, "-", "\\Flagged", ""),
        ])
        .await;
        let queue = Recorder::default();
        let report = push_changes(
            &mut session,
            &queue,
            vec![change(1, Flag::Seen, true), change(2, Flag::Flagged, false)],
        )
        .await
        .unwrap();
        assert_eq!(
            report,
            WriteBackReport {
                sent: 2,
                local_only_stars: 0,
                waiting: 0,
                ..WriteBackReport::default()
            }
        );
        assert_eq!(
            queue.calls(),
            ["flaggable folder", "finish 1 Seen", "finish 2 Flagged"]
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_server_without_star_support_keeps_stars_local_and_still_sends_read() {
        // 2925: PERMANENTFLAGS lists only \Deleted and \Seen.
        let (mut session, server) = test_writable_session(vec![
            select("\\Deleted \\Seen", 9, "READ-WRITE"),
            stored(2, "+", "\\Seen", "\\Seen"),
        ])
        .await;
        let queue = Recorder {
            unflaggable_moves: 1,
            ..Recorder::default()
        };
        let report = push_changes(
            &mut session,
            &queue,
            vec![change(1, Flag::Flagged, true), change(2, Flag::Seen, true)],
        )
        .await
        .unwrap();
        assert_eq!(
            report,
            WriteBackReport {
                sent: 1,
                local_only_stars: 1,
                waiting: 0,
                ..WriteBackReport::default()
            }
        );
        // No STORE was scripted for the star: sending one would have failed the script.
        assert_eq!(queue.calls(), ["unflaggable folder", "finish 2 Seen"]);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_reused_folder_name_is_never_written_to() {
        // The server now reports UIDVALIDITY 77, the change was made against 9.
        let (mut session, server) =
            test_writable_session(vec![select("\\Deleted \\Seen \\Flagged", 77, "READ-WRITE")])
                .await;
        let queue = Recorder::default();
        let report = push_changes(&mut session, &queue, vec![change(1, Flag::Seen, true)])
            .await
            .unwrap();
        assert_eq!(
            report,
            WriteBackReport {
                sent: 0,
                local_only_stars: 0,
                waiting: 1,
                ..WriteBackReport::default()
            }
        );
        assert_eq!(queue.calls(), ["retry 1 Seen"]);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_read_only_folder_keeps_changes_waiting_without_sending() {
        let (mut session, server) =
            test_writable_session(vec![select("\\Seen \\Flagged", 9, "READ-ONLY")]).await;
        let queue = Recorder::default();
        let report = push_changes(&mut session, &queue, vec![change(1, Flag::Seen, true)])
            .await
            .unwrap();
        assert_eq!(report.waiting, 1);
        assert_eq!(report.sent, 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn batches_same_flag_changes_into_one_uid_store_and_fetches_only_silent_uids() {
        let (mut session, server) = test_writable_session(vec![
            select("\\Seen \\Flagged", 9, "READ-WRITE"),
            (
                "UID STORE 1:3 +FLAGS (\\Seen)".into(),
                "* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n{tag} OK stored\r\n".into(),
            ),
            (
                "UID FETCH 2:3 (UID FLAGS)".into(),
                "* 2 FETCH (UID 2 FLAGS (\\Seen))\r\n{tag} OK fetched\r\n".into(),
            ),
        ])
        .await;
        let queue = Recorder::default();
        let report = push_changes(
            &mut session,
            &queue,
            vec![
                change(1, Flag::Seen, true),
                change(2, Flag::Seen, true),
                change(3, Flag::Seen, true),
            ],
        )
        .await
        .unwrap();
        assert_eq!(
            report,
            WriteBackReport {
                sent: 2,
                local_only_stars: 0,
                waiting: 1,
                ..WriteBackReport::default()
            }
        );
        assert_eq!(
            queue.calls(),
            [
                "flaggable folder",
                "finish 1 Seen",
                "finish 2 Seen",
                "retry 3 Seen"
            ]
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_refusal_or_unconfirmed_store_stays_queued_and_the_next_change_still_goes_out() {
        let (mut session, server) = test_writable_session(vec![
            select("\\Seen \\Flagged", 9, "READ-WRITE"),
            (
                "UID STORE 1:3 +FLAGS (\\Seen)".into(),
                "{tag} NO [CANNOT] nope\r\n".into(),
            ),
            ("UID STORE 1".into(), "{tag} NO [CANNOT] nope\r\n".into()),
            ("UID STORE 2".into(), "{tag} OK done\r\n".into()),
            // Asked what it holds, the server shows nothing: the message is gone.
            ("UID FETCH 2 (UID FLAGS)".into(), "{tag} OK done\r\n".into()),
            stored(3, "+", "\\Seen", "\\Seen"),
        ])
        .await;
        let queue = Recorder::default();
        let report = push_changes(
            &mut session,
            &queue,
            vec![
                change(1, Flag::Seen, true),
                change(2, Flag::Seen, true),
                change(3, Flag::Seen, true),
            ],
        )
        .await
        .unwrap();
        assert_eq!(
            report,
            WriteBackReport {
                sent: 1,
                local_only_stars: 0,
                waiting: 2,
                ..WriteBackReport::default()
            }
        );
        assert_eq!(
            queue.calls(),
            [
                "flaggable folder",
                "finish 3 Seen",
                "retry 1 Seen",
                "retry 2 Seen",
            ]
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_star_refused_by_a_server_that_never_said_is_given_up_on_once() {
        // No PERMANENTFLAGS: unknown. The refusal teaches us the folder cannot.
        let (mut session, server) = test_writable_session(vec![
            (
                "SELECT".into(),
                "* OK [UIDVALIDITY 9] x\r\n{tag} OK [READ-WRITE] done\r\n".into(),
            ),
            ("UID STORE 1".into(), "{tag} NO nope\r\n".into()),
        ])
        .await;
        let queue = Recorder {
            unflaggable_moves: 1,
            ..Recorder::default()
        };
        let report = push_changes(&mut session, &queue, vec![change(1, Flag::Flagged, true)])
            .await
            .unwrap();
        assert_eq!(report.local_only_stars, 1);
        assert_eq!(report.waiting, 0);
        assert_eq!(queue.calls(), ["unflaggable folder"]);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn single_uid_star_rejection_without_permanentflags_does_not_mark_folder_unflaggable() {
        let (mut session, server) = test_writable_session(vec![
            (
                "SELECT".into(),
                "* OK [UIDVALIDITY 9] x\r\n{tag} OK [READ-WRITE] done\r\n".into(),
            ),
            (
                "UID STORE 1:2 +FLAGS (\\Flagged)".into(),
                "{tag} NO nope\r\n".into(),
            ),
            ("UID STORE 1".into(), "{tag} NO nope\r\n".into()),
            stored(2, "+", "\\Flagged", "\\Flagged"),
        ])
        .await;
        let queue = Recorder::default();
        let report = push_changes(
            &mut session,
            &queue,
            vec![
                change(1, Flag::Flagged, true),
                change(2, Flag::Flagged, true),
            ],
        )
        .await
        .unwrap();
        assert_eq!(report.sent, 1);
        assert_eq!(report.waiting, 1);
        assert_eq!(report.local_only_stars, 0);
        assert_eq!(
            queue.calls(),
            ["flaggable folder", "finish 2 Flagged", "retry 1 Flagged"]
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn repeated_star_refusals_without_permanentflags_stop_probing_and_mark_unflaggable() {
        // 3 stars in batch: batch fails, probe 1 fails, probe 2 fails -> stops before UID 3.
        let (mut session, server) = test_writable_session(vec![
            (
                "SELECT".into(),
                "* OK [UIDVALIDITY 9] x\r\n{tag} OK [READ-WRITE] done\r\n".into(),
            ),
            (
                "UID STORE 1:3 +FLAGS (\\Flagged)".into(),
                "{tag} NO nope\r\n".into(),
            ),
            ("UID STORE 1".into(), "{tag} NO nope\r\n".into()),
            ("UID STORE 2".into(), "{tag} NO nope\r\n".into()),
        ])
        .await;
        let queue = Recorder {
            unflaggable_moves: 3,
            ..Recorder::default()
        };
        let report = push_changes(
            &mut session,
            &queue,
            vec![
                change(1, Flag::Flagged, true),
                change(2, Flag::Flagged, true),
                change(3, Flag::Flagged, true),
            ],
        )
        .await
        .unwrap();
        assert_eq!(report.sent, 0);
        assert_eq!(report.waiting, 0);
        assert_eq!(report.local_only_stars, 3);
        assert_eq!(queue.calls(), ["unflaggable folder"]);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_dropped_connection_is_an_error_and_confirms_nothing() {
        let (mut session, server) = test_writable_session(vec![
            select("\\Seen", 9, "READ-WRITE"),
            ("UID STORE 1".into(), "* BYE going away\r\n".into()),
        ])
        .await;
        let queue = Recorder::default();
        let result = push_changes(&mut session, &queue, vec![change(1, Flag::Seen, true)]).await;
        assert!(matches!(
            result,
            Err(ImapError::Net(crate::net::NetError::Connect(_)))
        ));
        assert!(queue.calls().iter().all(|call| !call.starts_with("finish")));
        let _ = server.await;
    }
    #[tokio::test]
    async fn provider_policy_keeps_flags_queued_and_never_downgrades_a_star_to_local_only() {
        for during_store in [false, true] {
            let policy =
                "{tag} NO Unsafe Login. Please contact kefu@188.com for help private-marker\r\n";
            let script = if during_store {
                vec![
                    (
                        "SELECT".into(),
                        "* OK [UIDVALIDITY 9] x\r\n{tag} OK [READ-WRITE] done\r\n".into(),
                    ),
                    ("UID STORE".into(), policy.into()),
                ]
            } else {
                vec![("SELECT".into(), policy.into())]
            };
            let (mut session, peer) = test_writable_session(script).await;
            let queue = Recorder::default();
            let error = push_changes(&mut session, &queue, vec![change(1, Flag::Flagged, true)])
                .await
                .unwrap_err();
            assert_eq!(error, ImapError::ProviderPolicy);
            assert_eq!(
                failed_round(error, 1, WriteBackReport::default()),
                RoundEnd::ProviderPolicy(WriteBackReport {
                    waiting: 1,
                    ..Default::default()
                })
            );
            assert!(
                queue.calls().is_empty(),
                "policy must neither acknowledge nor alter the queue"
            );
            peer.await.unwrap();
        }
        assert!(matches!(
            failed_round(ImapError::Rejected, 1, WriteBackReport::default()),
            RoundEnd::Retry(_)
        ));
    }

    #[derive(Default)]
    struct Deletions {
        calls: Mutex<Vec<String>>,
        give_back_on_failure: u32,
    }

    impl Deletions {
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
        fn record(&self, verb: &str, ids: &[String]) {
            self.calls
                .lock()
                .unwrap()
                .push(format!("{verb} {}", ids.join(",")));
        }
    }

    impl DeletionQueue for Deletions {
        fn dispatch_files(&self, _ids: &[String]) -> Result<Option<PendingFiles>, AppError> {
            Ok(None)
        }
        fn authorized(&self, _ids: &[String], _verified: &VerifiedFiles) -> Result<(), AppError> {
            Ok(())
        }
        fn deleted(&self, message_ids: &[String]) -> Result<(), AppError> {
            self.record("deleted", message_ids);
            Ok(())
        }
        fn deletion_failed(&self, message_ids: &[String]) -> Result<u32, AppError> {
            self.record("failed", message_ids);
            Ok(self.give_back_on_failure)
        }
        fn deletion_impossible(&self, message_ids: &[String]) -> Result<(), AppError> {
            self.record("impossible", message_ids);
            Ok(())
        }
        fn trash_copy(&self, message_ids: &[String], state: TrashCopy) -> Result<(), AppError> {
            self.record(&format!("copy {state:?}"), message_ids);
            Ok(())
        }
        fn deletion_interrupted(&self, message_ids: &[String]) -> Result<(), AppError> {
            self.record("interrupted", message_ids);
            Ok(())
        }
    }

    fn deletion(uid: u32, trash: Option<&str>) -> PendingDeletion {
        PendingDeletion {
            batch_id: "test".into(),
            message_id: format!("message-{uid}"),
            folder_id: "folder".into(),
            folder_remote_name: "INBOX".into(),
            uid_validity: 9,
            uid,
            target_remote_name: trash.map(str::to_owned),
            attempts: 0,
            trash_copy: TrashCopy::NotSent,
        }
    }

    fn copied(uid: u32, trash_copy: TrashCopy) -> PendingDeletion {
        PendingDeletion {
            trash_copy,
            ..deletion(uid, Some("Trash"))
        }
    }

    fn ok(command: &str) -> (String, String) {
        (command.into(), "{tag} OK done\r\n".into())
    }

    #[tokio::test]
    async fn a_server_with_move_gets_one_uid_move_into_trash() {
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 MOVE UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                (
                    "UID MOVE 4,7 \"Trash\"".into(),
                    "* 1 EXPUNGE\r\n* 1 EXPUNGE\r\n{tag} OK done\r\n".into(),
                ),
            ],
        )
        .await;
        let queue = Deletions::default();
        let report = push_deletions(
            &mut session,
            &queue,
            vec![deletion(7, Some("Trash")), deletion(4, Some("Trash"))],
            None,
        )
        .await
        .unwrap();
        assert_eq!(report.deleted, 2);
        assert_eq!(report.waiting, 0);
        assert_eq!(queue.calls(), ["deleted message-7,message-4"]);
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn without_move_trash_is_a_copy_then_an_expunge_of_exactly_those_uids() {
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ok("UID COPY 4 \"Trash\""),
                ok("UID STORE 4 +FLAGS.SILENT (\\Deleted)"),
                ok("UID EXPUNGE 4"),
            ],
        )
        .await;
        let queue = Deletions::default();
        let report = push_deletions(&mut session, &queue, vec![deletion(4, Some("Trash"))], None)
            .await
            .unwrap();
        assert_eq!(report.deleted, 1);
        assert_eq!(
            queue.calls(),
            [
                "copy Sent message-4",
                "copy Landed message-4",
                "deleted message-4"
            ]
        );
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn deleting_for_good_marks_and_expunges_only_the_chosen_uids() {
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 MOVE UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ok("UID STORE 5 +FLAGS.SILENT (\\Deleted)"),
                ok("UID EXPUNGE 5"),
            ],
        )
        .await;
        let queue = Deletions::default();
        let report = push_deletions(&mut session, &queue, vec![deletion(5, None)], None)
            .await
            .unwrap();
        assert_eq!(report.deleted, 1);
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn without_uidplus_nothing_is_expunged_and_the_messages_come_back() {
        // MOVE alone still covers Trash; deleting for good would need a plain
        // EXPUNGE, which could take other clients' \Deleted messages with it.
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 MOVE",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ok("UID MOVE 2 \"Trash\""),
            ],
        )
        .await;
        let queue = Deletions::default();
        let report = push_deletions(
            &mut session,
            &queue,
            vec![deletion(1, None), deletion(2, Some("Trash"))],
            None,
        )
        .await
        .unwrap();
        assert_eq!(report.deleted, 1);
        assert_eq!(report.deletions_given_back, 1);
        assert_eq!(queue.calls(), ["impossible message-1", "deleted message-2"]);
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_server_with_neither_move_nor_uidplus_is_never_touched() {
        let (mut session, server) = test_writable_session_with("IMAP4rev1", vec![]).await;
        let queue = Deletions::default();
        let report = push_deletions(&mut session, &queue, vec![deletion(3, Some("Trash"))], None)
            .await
            .unwrap();
        assert_eq!(report.deletions_given_back, 1);
        assert_eq!(queue.calls(), ["impossible message-3"]);
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_new_uid_generation_gives_the_deletion_back_without_acting() {
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 MOVE UIDPLUS",
            vec![select("\\Deleted \\Seen \\*", 10, "READ-WRITE")],
        )
        .await;
        let queue = Deletions::default();
        let report = push_deletions(&mut session, &queue, vec![deletion(3, Some("Trash"))], None)
            .await
            .unwrap();
        assert_eq!(report.deletions_given_back, 1);
        assert_eq!(queue.calls(), ["impossible message-3"]);
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_refused_move_stays_queued_until_it_has_failed_too_often() {
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 MOVE UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                (
                    "UID MOVE 3 \"Trash\"".into(),
                    "{tag} NO [TRYCREATE] no such mailbox\r\n".into(),
                ),
            ],
        )
        .await;
        let queue = Deletions::default();
        let report = push_deletions(&mut session, &queue, vec![deletion(3, Some("Trash"))], None)
            .await
            .unwrap();
        assert_eq!(report.waiting, 1);
        assert_eq!(report.deleted, 0);
        assert_eq!(queue.calls(), ["failed message-3"]);
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_refused_expunge_after_the_copy_retries_only_the_removal() {
        // Round one: the copy lands but the original cannot be expunged.
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ok("UID COPY 4 \"Trash\""),
                ok("UID STORE 4 +FLAGS.SILENT (\\Deleted)"),
                ("UID EXPUNGE 4".into(), "{tag} NO try later\r\n".into()),
            ],
        )
        .await;
        let queue = Deletions::default();
        let report = push_deletions(&mut session, &queue, vec![deletion(4, Some("Trash"))], None)
            .await
            .unwrap();
        assert_eq!((report.deleted, report.waiting), (0, 1));
        assert_eq!(
            queue.calls(),
            [
                "copy Sent message-4",
                "copy Landed message-4",
                "failed message-4"
            ]
        );
        drop(session);
        server.await.unwrap();

        // Round two never copies again; the script has no COPY to accept.
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ok("UID STORE 4 +FLAGS.SILENT (\\Deleted)"),
                ok("UID EXPUNGE 4"),
            ],
        )
        .await;
        let queue = Deletions::default();
        let report = push_deletions(
            &mut session,
            &queue,
            vec![copied(4, TrashCopy::Landed)],
            None,
        )
        .await
        .unwrap();
        assert_eq!(report.deleted, 1);
        assert_eq!(queue.calls(), ["deleted message-4"]);
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_landed_copy_is_never_moved_again_even_once_the_server_has_move() {
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 MOVE UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ok("UID STORE 4 +FLAGS.SILENT (\\Deleted)"),
                ok("UID EXPUNGE 4"),
                ok("UID MOVE 5 \"Trash\""),
            ],
        )
        .await;
        let queue = Deletions::default();
        let report = push_deletions(
            &mut session,
            &queue,
            vec![deletion(5, Some("Trash")), copied(4, TrashCopy::Landed)],
            None,
        )
        .await
        .unwrap();
        assert_eq!(report.deleted, 2);
        assert_eq!(queue.calls(), ["deleted message-4", "deleted message-5"]);
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_copy_whose_answer_never_came_is_given_back_without_touching_the_server() {
        let (mut session, server) = test_writable_session_with("IMAP4rev1 UIDPLUS", vec![]).await;
        let queue = Deletions::default();
        let report = push_deletions(&mut session, &queue, vec![copied(4, TrashCopy::Sent)], None)
            .await
            .unwrap();
        assert_eq!(report.deletions_given_back, 1);
        assert_eq!(queue.calls(), ["impossible message-4"]);
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_connection_lost_during_the_copy_leaves_it_marked_sent() {
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ("UID COPY 4".into(), "* BYE going away\r\n".into()),
            ],
        )
        .await;
        let queue = Deletions::default();
        let result =
            push_deletions(&mut session, &queue, vec![deletion(4, Some("Trash"))], None).await;
        assert!(result.is_err_and(|error| !error.session_usable()));
        // Still `Sent`: the next claim gives it back instead of copying again.
        assert_eq!(queue.calls(), ["copy Sent message-4"]);
        let _ = server.await;
    }

    #[tokio::test]
    async fn a_refused_copy_changed_nothing_and_may_be_sent_again() {
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                (
                    "UID COPY 4".into(),
                    "{tag} NO [OVERQUOTA] mailbox full\r\n".into(),
                ),
            ],
        )
        .await;
        let queue = Deletions::default();
        let report = push_deletions(&mut session, &queue, vec![deletion(4, Some("Trash"))], None)
            .await
            .unwrap();
        assert_eq!((report.deleted, report.waiting), (0, 1));
        assert_eq!(
            queue.calls(),
            [
                "copy Sent message-4",
                "copy NotSent message-4",
                "failed message-4"
            ]
        );
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_connection_lost_after_the_copy_counts_the_removal_as_a_try() {
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ok("UID COPY 4 \"Trash\""),
                ("UID STORE 4".into(), "* BYE going away\r\n".into()),
            ],
        )
        .await;
        let queue = Deletions::default();
        let result =
            push_deletions(&mut session, &queue, vec![deletion(4, Some("Trash"))], None).await;
        assert!(result.is_err());
        assert_eq!(
            queue.calls(),
            [
                "copy Sent message-4",
                "copy Landed message-4",
                "interrupted message-4"
            ]
        );
        let _ = server.await;
    }

    #[tokio::test]
    async fn a_connection_lost_during_a_move_counts_as_a_try() {
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 MOVE UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ("UID MOVE 3".into(), "* BYE going away\r\n".into()),
            ],
        )
        .await;
        let queue = Deletions::default();
        let result =
            push_deletions(&mut session, &queue, vec![deletion(3, Some("Trash"))], None).await;
        assert!(result.is_err());
        assert_eq!(queue.calls(), ["interrupted message-3"]);
        let _ = server.await;
    }

    fn recording_diagnostics() -> (
        DeletionDiagnostics,
        std::sync::Arc<Mutex<Vec<DiagnosticEvent>>>,
    ) {
        let events = std::sync::Arc::new(Mutex::new(Vec::new()));
        let recorded = events.clone();
        let sink: DiagnosticSink =
            std::sync::Arc::new(move |event| recorded.lock().unwrap().push(event));
        (DeletionDiagnostics::new(sink, "account-1"), events)
    }

    #[tokio::test]
    async fn diagnostics_name_the_refused_command_without_folder_names_or_uids() {
        use crate::diagnostics::ImapDiagnosticOutcome;
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ok("UID COPY 4 \"Trash\""),
                ok("UID STORE 4 +FLAGS.SILENT (\\Deleted)"),
                ("UID EXPUNGE 4".into(), "{tag} NO try later\r\n".into()),
            ],
        )
        .await;
        let queue = Deletions::default();
        let (diagnostics, events) = recording_diagnostics();
        let retried = PendingDeletion {
            attempts: 2,
            ..deletion(4, Some("Trash"))
        };
        push_deletions(&mut session, &queue, vec![retried], Some(&diagnostics))
            .await
            .unwrap();
        let events = events.lock().unwrap().clone();
        let [
            DiagnosticEvent::ImapDeletionFailure {
                command,
                outcome,
                messages,
                attempt,
                move_advertised,
                uidplus_advertised,
                ..
            },
        ] = events.as_slice()
        else {
            panic!("expected one deletion failure, got {events:?}");
        };
        assert_eq!(*command, ImapDeletionCommand::UidExpunge);
        assert_eq!(*outcome, ImapDiagnosticOutcome::Rejected);
        assert_eq!((*messages, *attempt), (1, 3));
        assert_eq!((*move_advertised, *uidplus_advertised), (false, true));
        let json = serde_json::to_string(&events[0]).unwrap();
        assert!(
            json.contains("\"event\":\"imap_deletion_failure\""),
            "{json}"
        );
        assert!(json.contains("\"command\":\"uid_expunge\""), "{json}");
        for private in ["INBOX", "Trash", "message-4", "try later"] {
            assert!(!json.contains(private), "{json}");
        }
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn diagnostics_record_a_lost_copy_and_why_deletions_came_back_unsent() {
        use crate::diagnostics::ImapDiagnosticOutcome;
        // No UIDPLUS: deleting for good is impossible, and a copy that went
        // out unanswered is never sent again.
        let (mut session, server) = test_writable_session_with("IMAP4rev1 MOVE", vec![]).await;
        let queue = Deletions::default();
        let (diagnostics, events) = recording_diagnostics();
        push_deletions(
            &mut session,
            &queue,
            vec![deletion(1, None), copied(2, TrashCopy::Sent)],
            Some(&diagnostics),
        )
        .await
        .unwrap();
        assert_eq!(
            *events.lock().unwrap(),
            [
                DiagnosticEvent::ImapDeletionGivenBack {
                    context: diagnostics.context,
                    reason: ImapDeletionGiveBack::Unsupported,
                    messages: 1,
                    move_advertised: true,
                    uidplus_advertised: false,
                },
                DiagnosticEvent::ImapDeletionGivenBack {
                    context: diagnostics.context,
                    reason: ImapDeletionGiveBack::CopyUnconfirmed,
                    messages: 1,
                    move_advertised: true,
                    uidplus_advertised: false,
                },
            ]
        );
        drop(session);
        server.await.unwrap();

        // A copy whose connection dropped is named with its outcome class.
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ("UID COPY 4".into(), "* BYE going away\r\n".into()),
            ],
        )
        .await;
        let (diagnostics, events) = recording_diagnostics();
        let result = push_deletions(
            &mut session,
            &Deletions::default(),
            vec![deletion(4, Some("Trash"))],
            Some(&diagnostics),
        )
        .await;
        assert!(result.is_err());
        assert!(matches!(
            events.lock().unwrap().as_slice(),
            [DiagnosticEvent::ImapDeletionFailure {
                command: ImapDeletionCommand::UidCopy,
                outcome: ImapDiagnosticOutcome::Transport,
                messages: 1,
                attempt: 1,
                ..
            }]
        ));
        let _ = server.await;
    }

    #[tokio::test]
    async fn a_large_group_goes_out_in_chunks_each_confirmed_on_its_own() {
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ok("UID COPY 1:100 \"Trash\""),
                ok("UID STORE 1:100 +FLAGS.SILENT (\\Deleted)"),
                ok("UID EXPUNGE 1:100"),
                ("UID COPY 101:150".into(), "* BYE going away\r\n".into()),
            ],
        )
        .await;
        let queue = Deletions::default();
        let deletions = (1..=150).map(|uid| deletion(uid, Some("Trash"))).collect();
        let result = push_deletions(&mut session, &queue, deletions, None).await;
        assert!(result.is_err());
        let calls = queue.calls();
        let verbs: Vec<&str> = calls
            .iter()
            .map(|call| call.split(" message-").next().unwrap_or_default())
            .collect();
        assert_eq!(verbs, ["copy Sent", "copy Landed", "deleted", "copy Sent"]);
        // The first chunk is done; only the second is left `Sent`.
        assert!(calls[2].ends_with(",message-100"));
        assert!(calls[3].starts_with("copy Sent message-101,"));
        let _ = server.await;
    }

    #[tokio::test]
    async fn claimed_sent_copy_is_given_back_with_diagnostics_while_landed_copy_finishes_removal() {
        use crate::{
            accounts::sync_plan::tests::config,
            imap::FolderStatus,
            mail::{EmailListQuery, FolderRole},
            secrets::test_support::MemorySecrets,
            storage::messages::SyncTarget,
            sync::{folders::FolderRecord, headers::MessageRecord},
        };
        use chrono::TimeZone;
        use serde_json::json;

        let dir = tempfile::TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": uuid::Uuid::new_v4().to_string(),
                    "config": config(json!({"kind":"direct"})),
                }))
                .unwrap(),
            )
            .unwrap();
        let folder_record = |name: &str, role: FolderRole, unseen: u32| FolderRecord {
            remote_name: name.into(),
            parent_remote_name: None,
            name: name.into(),
            delimiter: Some("/".into()),
            role,
            selectable: true,
            attributes: vec![],
            status: Some(FolderStatus {
                messages: 2,
                unseen,
                uid_next: Some(10),
                uid_validity: Some(9),
                highest_modseq: None,
            }),
        };
        service
            .store_folders(
                &account.id,
                &account.mailbox_source_id,
                &[
                    folder_record("INBOX", FolderRole::Inbox, 2),
                    folder_record("Trash", FolderRole::Trash, 0),
                ],
            )
            .unwrap();
        let inbox = service
            .mail_folders(&account.id)
            .unwrap()
            .into_iter()
            .find(|f| f.role == FolderRole::Inbox)
            .unwrap();
        let target = SyncTarget {
            account_id: account.id.clone(),
            mailbox_source_id: account.mailbox_source_id.clone(),
            folder_id: inbox.id.clone(),
            uid_validity: 9,
        };
        service.ensure_generation(&target, "2026-12-01").unwrap();
        let msg = |uid: u32| MessageRecord {
            uid,
            message_id_header: Some(format!("<m{uid}@example.test>")),
            original_message_id: None,
            provider_identity: None,
            sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
            in_reply_to: None,
            references_header: None,
            subject: format!("Subject {uid}"),
            from_name: None,
            from_address: "a@example.test".into(),
            to_addresses: vec![],
            cc_addresses: vec![],
            reply_to_addresses: vec![],
            received_at: format!("2026-12-16T00:0{uid}:00.000Z"),
            sent_at: None,
            size: Some(100),
            is_read: false,
            is_flagged: false,
            flags: vec![],
            has_attachment: false,
            detected_category: crate::mail::MailCategory::personal(),
            is_code_candidate: false,
            list_unsubscribe: None,
            list_unsubscribe_post: None,
        };
        service
            .store_message_batch(&target, &[msg(1), msg(3)], 3)
            .unwrap();
        let listed = service
            .list_emails(&EmailListQuery {
                account_ids: Some(vec![account.id.clone()]),
                folder_id: Some(inbox.id.clone()),
                ..EmailListQuery::default()
            })
            .unwrap();
        let first = listed
            .items
            .iter()
            .find(|m| m.subject == "Subject 1")
            .unwrap()
            .id
            .clone();
        let third = listed
            .items
            .iter()
            .find(|m| m.subject == "Subject 3")
            .unwrap()
            .id
            .clone();
        let t0 = chrono::Utc
            .with_ymd_and_hms(2026, 12, 17, 12, 0, 0)
            .unwrap();
        service
            .schedule_deletion(
                &[first.clone(), third.clone()],
                false,
                t0,
                chrono::Duration::zero(),
            )
            .unwrap();
        let (initial, _) = service.claim_due_deletions(&account.id, t0).unwrap();
        assert_eq!(initial.len(), 2);
        service
            .note_trash_copy(&[first.clone(), third.clone()], TrashCopy::Sent)
            .unwrap();
        service
            .note_trash_copy(std::slice::from_ref(&third), TrashCopy::Landed)
            .unwrap();

        // Next round claims both rows; `push_deletions` gives `first` back
        // with `CopyUnconfirmed` diagnostics and finishes removing `third`.
        let (due, claimed_given_back) = service.claim_due_deletions(&account.id, t0).unwrap();
        assert_eq!((due.len(), claimed_given_back), (2, 0));
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 UIDPLUS",
            vec![
                select("\\Deleted \\Seen \\*", 9, "READ-WRITE"),
                ok("UID STORE 3 +FLAGS.SILENT (\\Deleted)"),
                ok("UID EXPUNGE 3"),
            ],
        )
        .await;
        let (diagnostics, events) = recording_diagnostics();
        let queue = Mutex::new(service);
        let claimed = ClaimedDeletions::new(&queue, &due);
        let report = push_deletions(&mut session, &claimed, due, Some(&diagnostics))
            .await
            .unwrap();
        assert_eq!((report.deleted, report.deletions_given_back), (1, 1));
        assert_eq!(
            *events.lock().unwrap(),
            [DiagnosticEvent::ImapDeletionGivenBack {
                context: diagnostics.context,
                reason: ImapDeletionGiveBack::CopyUnconfirmed,
                messages: 1,
                move_advertised: false,
                uidplus_advertised: true,
            }]
        );
        let service = queue.into_inner().unwrap();
        let visible_subjects: Vec<String> = service
            .list_emails(&EmailListQuery {
                account_ids: Some(vec![account.id.clone()]),
                folder_id: Some(inbox.id.clone()),
                ..EmailListQuery::default()
            })
            .unwrap()
            .items
            .into_iter()
            .map(|m| m.subject)
            .collect();
        assert_eq!(visible_subjects, ["Subject 1"]);
        drop(session);
        server.await.unwrap();
    }

    #[test]
    fn writable_mailbox_keeps_handles_keyword_wildcard_separately_from_system_flags() {
        let with_wildcard = crate::imap::WritableMailbox {
            uid_validity: 9,
            permanent_flags: vec!["\\Seen".into(), "\\Flagged".into(), "\\*".into()],
            read_only: false,
            exists: None,
        };
        assert_eq!(with_wildcard.keeps("$Forwarded"), Some(true));
        assert_eq!(with_wildcard.keeps("\\Answered"), Some(false));

        let without_wildcard = crate::imap::WritableMailbox {
            uid_validity: 9,
            permanent_flags: vec!["\\Seen".into(), "\\Flagged".into(), "\\Answered".into()],
            read_only: false,
            exists: None,
        };
        assert_eq!(without_wildcard.keeps("\\Answered"), Some(true));
        assert_eq!(without_wildcard.keeps("$Forwarded"), Some(false));
    }

    #[tokio::test]
    async fn imap_writeback_pushes_answered_and_silently_degrades_unsupported_forwarded() {
        let (mut session, server) = test_writable_session(vec![
            select("\\Seen \\Flagged \\Answered", 9, "READ-WRITE"),
            (
                "UID STORE 10 +FLAGS (\\Answered)".into(),
                "* 1 FETCH (UID 10 FLAGS (\\Seen \\Answered))\r\n{tag} OK done\r\n".into(),
            ),
        ])
        .await;
        let queue = Recorder::default();
        let report = push_changes(
            &mut session,
            &queue,
            vec![
                change(10, Flag::Answered, true),
                change(11, Flag::Forwarded, true),
            ],
        )
        .await
        .unwrap();
        assert_eq!(report.sent, 1);
        assert_eq!(report.local_only_stars, 0);
        assert_eq!(report.waiting, 0);
        assert_eq!(
            queue.calls(),
            vec![
                "flaggable folder",
                "local 11 Forwarded",
                "finish 10 Answered",
            ]
        );
        drop(session);
        server.await.unwrap();
    }
}
