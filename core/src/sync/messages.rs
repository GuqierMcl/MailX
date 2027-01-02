//! Bounded per-folder metadata synchronization. Plans are pure; network operations
//! never hold the account service or a SQLite transaction.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{Duration, NaiveDate, Utc};
use tokio::time::Instant;

use crate::accounts::messages::{CachedMessage, FolderSyncCursor, SyncTarget};
use crate::error::{AppError, ErrorCode};
use crate::events::NewMailMessage;
use crate::imap::{ExaminedMailbox, FolderStatus, ImapError, Session};
use crate::mail::FolderRole;

use super::diagnostics::StoredMail;
use super::headers::{MessageRecord, parse_header};
use super::manager::{Shared, SyncError, SyncFailure, WorkerToken, with_store};

const WINDOW_DAYS: i64 = 30;
const WINDOW_LIMIT: usize = 1_000;
/// Cap on starred messages outside the ordinary date window pulled per folder,
/// so a mailbox with thousands of historical stars stays bounded.
pub(super) const FLAGGED_WINDOW_LIMIT: usize = 500;
/// Cap on unread messages outside the ordinary window selection pulled per
/// folder, so a mailbox with thousands of historical unread mails stays bounded.
pub(super) const UNSEEN_WINDOW_LIMIT: usize = 500;
const HEADER_BATCH_SIZE: usize = 200;
const FLAGS_BATCH_SIZE: usize = 500;
const FLAGS_RETRY_BATCH_SIZE: usize = 25;
/// Mail received longer ago than this (e.g. found after days offline) is old
/// news and never notified.
const NEW_MAIL_MAX_AGE_HOURS: i64 = 24;
/// How long a folder whose STATUS is unchanged may skip the full round. The
/// periodic full round also catches changes STATUS cannot show, such as
/// `\Flagged` being set or a message being replaced by another.
pub(super) const FULL_RECONCILE_INTERVAL: std::time::Duration =
    std::time::Duration::from_secs(10 * 60);

/// STATUS of a folder when it last completed a full round, kept in memory by
/// the account worker. Starting a worker therefore always begins with full rounds.
#[derive(Debug, Clone, Copy)]
pub(super) struct StatusSnapshot {
    status: FolderStatus,
    effective_unseen: u32,
    reconciled_at: Instant,
}

/// Reconciled folder counts for Microsoft Graph and Exchange EWS, kept in memory
/// by the account worker so quiet polling rounds reuse calibrated unread counts
/// without repeating filtered queries until counts change or the periodic
/// reconcile interval elapses.
#[derive(Debug, Clone, Copy)]
pub(super) struct RemoteCountSnapshot {
    pub server_unread: u32,
    pub server_total: u32,
    pub effective_unseen: u32,
    pub reconciled_at: Instant,
}

#[derive(Debug, Default)]
pub(super) struct FolderMemory {
    statuses: HashMap<String, StatusSnapshot>,
    identity_before: HashMap<String, (u32, i64)>,
    remote_counts: HashMap<String, RemoteCountSnapshot>,
    /// Non-INBOX folders whose `EXAMINE` completed with `NO`/`BAD` in the
    /// current `LIST` cycle. Skipped on routine rounds until the next `LIST`
    /// refresh or explicit full reconcile (`reconcile.all`).
    rejected_examine: HashMap<String, SyncFailure>,
    /// `(uid_validity, max_probed_deficit)` per folder already probed for
    /// newly-unhidden historical messages, where `deficit = remote_total - local_present`.
    /// Keying by deficit ensures normal incoming emails do not re-trigger probes
    /// on servers whose `EXISTS` permanently exceeds searchable messages.
    history_gap_probed: HashMap<String, (u32, u32)>,
    /// Pre-round `folders.total_count` baseline `(uid_validity, total)` preserved
    /// across mid-round failures after `update_folder_counts` commits, so a retry
    /// round on `Days90`/`Year1` does not lose an `unhidden_jump` signal.
    unsettled_prev_total: HashMap<String, (u32, u32)>,
}

impl FolderMemory {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn clear(&mut self) {
        self.statuses.clear();
        self.remote_counts.clear();
        self.rejected_examine.clear();
    }

    pub(super) fn clear_rejected_examine(&mut self) {
        self.rejected_examine.clear();
    }

    pub(super) fn retain_targets(&mut self, targets: &[(String, String)]) {
        let keep: HashSet<&str> = targets.iter().map(|(id, _)| id.as_str()).collect();
        self.statuses.retain(|id, _| keep.contains(id.as_str()));
        self.remote_counts
            .retain(|id, _| keep.contains(id.as_str()));
        self.rejected_examine
            .retain(|id, _| keep.contains(id.as_str()));
        self.history_gap_probed
            .retain(|id, _| keep.contains(id.as_str()));
        self.unsettled_prev_total
            .retain(|id, _| keep.contains(id.as_str()));
    }

    pub(super) fn remove(&mut self, folder_id: &str) -> Option<StatusSnapshot> {
        self.remote_counts.remove(folder_id);
        self.statuses.remove(folder_id)
    }

    pub(super) fn insert(&mut self, folder_id: String, snapshot: StatusSnapshot) {
        self.rejected_examine.remove(&folder_id);
        self.statuses.insert(folder_id, snapshot);
    }

    pub(super) fn take_remote_counts(&mut self, folder_id: &str) -> Option<RemoteCountSnapshot> {
        self.remote_counts.remove(folder_id)
    }

    pub(super) fn insert_remote_counts(
        &mut self,
        folder_id: String,
        snapshot: RemoteCountSnapshot,
    ) {
        self.remote_counts.insert(folder_id, snapshot);
    }

    pub(super) fn rejected_examine(&self, folder_id: &str) -> Option<&SyncFailure> {
        self.rejected_examine.get(folder_id)
    }

    pub(super) fn remember_rejected_examine(&mut self, folder_id: String, failure: SyncFailure) {
        self.rejected_examine.insert(folder_id, failure);
    }

    pub(super) fn can_probe_history_gap(
        &self,
        folder_id: &str,
        uid_validity: u32,
        deficit: u32,
    ) -> bool {
        if deficit == 0 {
            return false;
        }
        match self.history_gap_probed.get(folder_id) {
            Some(&(prev_uv, prev_deficit)) if prev_uv == uid_validity => deficit > prev_deficit,
            _ => true,
        }
    }

    pub(super) fn record_history_gap_probed(
        &mut self,
        folder_id: String,
        uid_validity: u32,
        deficit: u32,
    ) {
        let next_deficit = match self.history_gap_probed.get(&folder_id) {
            Some(&(prev_uv, prev_deficit)) if prev_uv == uid_validity => prev_deficit.max(deficit),
            _ => deficit,
        };
        self.history_gap_probed
            .insert(folder_id, (uid_validity, next_deficit));
    }

    pub(super) fn effective_prev_total(
        &mut self,
        folder_id: &str,
        uid_validity: u32,
        stored_total: Option<u32>,
    ) -> Option<u32> {
        if let Some(&(prev_uv, baseline)) = self.unsettled_prev_total.get(folder_id)
            && prev_uv == uid_validity
        {
            return Some(baseline);
        }
        if let Some(total) = stored_total {
            self.unsettled_prev_total
                .insert(folder_id.to_owned(), (uid_validity, total));
            Some(total)
        } else {
            None
        }
    }

    pub(super) fn clear_unsettled_prev_total(&mut self, folder_id: &str) {
        self.unsettled_prev_total.remove(folder_id);
    }

    pub(super) fn reset_generation_history_state(&mut self, folder_id: &str) {
        self.unsettled_prev_total.remove(folder_id);
        self.history_gap_probed.remove(folder_id);
    }
}

/// Only user-facing mail folders pull historical unread messages outside the
/// ordinary window; spam, trash, drafts and sent never waste bandwidth on them.
pub(super) fn pulls_historical_unseen(role: FolderRole) -> bool {
    matches!(
        role,
        FolderRole::Inbox | FolderRole::Archive | FolderRole::Other
    )
}

/// User-facing folders whose historical starred messages participate in the
/// unified Starred view (excludes junk, trash, and drafts).
pub(super) fn pulls_historical_flagged(role: FolderRole) -> bool {
    matches!(
        role,
        FolderRole::Inbox | FolderRole::Archive | FolderRole::Sent | FolderRole::Other
    )
}

/// Builds a canonical flag list for synthetic out-of-window flag convergence
/// updates without dropping existing draft/reply/forward state.
pub(super) fn synthesized_flags(
    is_read: bool,
    is_flagged: bool,
    is_draft: bool,
    is_replied: bool,
    is_forwarded: bool,
) -> Vec<String> {
    let mut flags = Vec::new();
    if is_read {
        flags.push("\\Seen".into());
    }
    if is_flagged {
        flags.push("\\Flagged".into());
    }
    if is_draft {
        flags.push("\\Draft".into());
    }
    if is_replied {
        flags.push("\\Answered".into());
    }
    if is_forwarded {
        flags.push("$Forwarded".into());
    }
    flags
}

/// Unchanged UIDVALIDITY, UIDNEXT, MESSAGES, UNSEEN and HIGHESTMODSEQ mean no
/// message arrived, disappeared or changed read/flag state since the last full
/// round. Without UIDNEXT an arrival plus an expunge could look unchanged, so
/// such servers never skip.
fn can_skip(previous: Option<&StatusSnapshot>, status: &FolderStatus, now: Instant) -> bool {
    previous.is_some_and(|previous| {
        status.uid_next.is_some()
            && status.uid_validity.is_some()
            && previous.status == *status
            && now.duration_since(previous.reconciled_at) < FULL_RECONCILE_INTERVAL
    })
}

#[derive(Debug, PartialEq, Eq)]
struct MessagePlan {
    fetch: Vec<u32>,
    refresh_flags: Vec<u32>,
    deleted: Vec<u32>,
    capped: bool,
}

/// SEARCH has already completed successfully. Its full result, rather than
/// the capped selection, is the only authority for disappearance in this range.
/// Starred messages outside the date window are fetched up to
/// [`FLAGGED_WINDOW_LIMIT`], and unread messages outside the selection in
/// user-facing folders are fetched up to [`UNSEEN_WINDOW_LIMIT`]. Existing
/// starred cache rows always refresh their flags so unstarring an older message
/// converges without treating it as deleted; cached out-of-window unread rows
/// refresh too, but only the ones an authoritative `UID SEARCH UNSEEN` no
/// longer reports (`None` when that search could not run, which sweeps them).
fn plan_messages(
    cursor: &FolderSyncCursor,
    cached: &[CachedMessage],
    server_uids: &[u32],
    flagged_uids: &[u32],
    unseen_uids: Option<&[u32]>,
    pulls_unseen: bool,
    unseen_is_reliable: bool,
) -> MessagePlan {
    let remote: HashSet<u32> = server_uids.iter().copied().collect();
    let cached_ids: HashSet<u32> = cached.iter().map(|item| item.uid).collect();
    let mut selected: Vec<u32> = remote.iter().copied().collect();
    selected.sort_unstable_by(|a, b| b.cmp(a));
    let capped = selected.len() > WINDOW_LIMIT;
    selected.truncate(WINDOW_LIMIT);

    let selected_ids: HashSet<u32> = selected.iter().copied().collect();
    let mut extra_flagged: Vec<u32> = flagged_uids
        .iter()
        .copied()
        .filter(|uid| !selected_ids.contains(uid))
        .collect();
    extra_flagged.sort_unstable_by(|a, b| b.cmp(a));
    extra_flagged.dedup();
    extra_flagged.truncate(FLAGGED_WINDOW_LIMIT);

    let mut extra_unseen: Vec<u32> = if pulls_unseen {
        unseen_uids
            .unwrap_or_default()
            .iter()
            .copied()
            .filter(|uid| !selected_ids.contains(uid))
            .collect()
    } else {
        Vec::new()
    };
    extra_unseen.sort_unstable_by(|a, b| b.cmp(a));
    extra_unseen.dedup();
    extra_unseen.truncate(UNSEEN_WINDOW_LIMIT);

    let mut fetch: Vec<u32> = selected
        .iter()
        .chain(extra_flagged.iter())
        .chain(extra_unseen.iter())
        .filter(|uid| !cached_ids.contains(uid))
        .copied()
        .collect();
    fetch.sort_unstable_by(|a, b| b.cmp(a));
    fetch.dedup();

    let deleted: Vec<u32> = cached
        .iter()
        .filter(|item| {
            item.received_at.as_str() >= cursor.window_start.as_str() && !remote.contains(&item.uid)
        })
        .map(|item| item.uid)
        .collect();
    let deleted_ids: HashSet<u32> = deleted.iter().copied().collect();

    // An UNSEEN search that actually ran already names every remaining unread
    // message, so only the cached ones it dropped can have changed. Without one
    // (folder ineligible, or the server refused the search) the cache is the
    // only hint and every unread row is re-checked, bounded like the fetch.
    let still_unread: Option<HashSet<u32>> = unseen_uids
        .filter(|_| unseen_is_reliable)
        .map(|uids| uids.iter().copied().collect());
    let cached_unread: HashSet<u32> = cached
        .iter()
        .filter(|item| !item.is_read)
        .map(|item| item.uid)
        .collect();
    let mut cached_unseen_refresh: Vec<u32> = if pulls_unseen {
        cached
            .iter()
            .filter(|item| {
                !item.is_read
                    && !selected_ids.contains(&item.uid)
                    && !deleted_ids.contains(&item.uid)
                    && still_unread
                        .as_ref()
                        .is_none_or(|unread| !unread.contains(&item.uid))
            })
            .map(|item| item.uid)
            .collect()
    } else {
        Vec::new()
    };
    cached_unseen_refresh.sort_unstable_by(|a, b| b.cmp(a));
    cached_unseen_refresh.dedup();
    cached_unseen_refresh.truncate(UNSEEN_WINDOW_LIMIT);

    let mut refresh_flags: Vec<u32> = selected
        .into_iter()
        .chain(extra_flagged)
        // Out-of-window unread mail the cache does not hold yet is fetched with
        // headers above; one already cached as unread is confirmed by the search
        // itself, so only a cached row the search contradicts needs flags.
        .chain(
            extra_unseen
                .into_iter()
                .filter(|uid| !cached_unread.contains(uid)),
        )
        .filter(|uid| cached_ids.contains(uid) && !deleted_ids.contains(uid))
        .chain(
            cached
                .iter()
                .filter(|item| item.is_flagged && !deleted_ids.contains(&item.uid))
                .map(|item| item.uid),
        )
        .chain(cached_unseen_refresh)
        .collect();
    refresh_flags.sort_unstable_by(|a, b| b.cmp(a));
    refresh_flags.dedup();

    MessagePlan {
        fetch,
        refresh_flags,
        deleted,
        capped,
    }
}

/// Turns a store write into a sync result, noting whether it changed visible data.
fn written(result: Option<usize>, changed: &mut bool) -> Result<(), SyncError> {
    match result {
        None => Err(SyncError::Stale),
        Some(rows) => {
            *changed |= rows > 0;
            Ok(())
        }
    }
}

/// What a folder round produced, kept even when the round fails part way.
#[derive(Debug, Default)]
pub(super) struct FolderRound {
    /// Visible data changed, so the UI refreshes for what was already committed.
    pub changed: bool,
    /// New unread inbox mail stored in this round.
    pub arrivals: Vec<NewMailMessage>,
    /// Everything stored in this round, counted for the diagnostic log.
    pub stored: StoredMail,
    /// Cached mails whose flags the server would not confirm; they keep their
    /// last known state. Reported as a retryable warning, not a failure.
    pub unresolved_flags: usize,
    /// Incoming rule side effects produced during this folder round.
    pub rule_effects: crate::storage::rules::IncomingRuleEffects,
}

async fn repair_identities(
    shared: &std::sync::Arc<Shared>,
    token: &WorkerToken,
    session: &mut Session,
    target: SyncTarget,
    memory: &mut FolderMemory,
    examine: Option<&str>,
) -> Result<bool, SyncError> {
    let Some(cap) = session.identity_capability() else {
        return Ok(false);
    };
    if target.uid_validity == 0 {
        return Ok(false);
    }
    let before = memory
        .identity_before
        .get(&target.folder_id)
        .filter(|(generation, uid)| *generation == target.uid_validity && *uid > 0)
        .map_or(i64::MAX, |(_, uid)| *uid);
    let guard = target.clone();
    let page = with_store(shared, token, move |s| {
        s.storage().identity_page(&guard, before, cap)
    })
    .await?;
    memory
        .identity_before
        .insert(target.folder_id.clone(), (target.uid_validity, page.before));
    if page.positions.is_empty() {
        return Ok(false);
    }
    if let Some(name) = examine {
        match session.examine(name).await {
            Ok(info) if info.uid_validity == target.uid_validity => (),
            Ok(_) => return Ok(false),
            Err(error) if error.session_usable() => return Ok(false),
            Err(error) => return Err(error.into()),
        }
    }
    let uids = page.positions.keys().copied().collect::<Vec<_>>();
    let values = session.fetch_provider_ids(&uids).await?;
    if values.is_empty() {
        return Ok(false);
    }
    let revision = token.revision;
    with_store(shared, token, move |s| {
        s.storage_mut()
            .save_provider_ids(&target, revision, &page.positions, &values)
    })
    .await
}

/// Syncs one folder.
pub(super) async fn sync_folder(
    shared: &std::sync::Arc<Shared>,
    token: &WorkerToken,
    folder_id: &str,
    remote_name: &str,
    session: &mut Session,
    memory: &mut FolderMemory,
    round: &mut FolderRound,
) -> Result<(), SyncError> {
    let changed = &mut round.changed;
    // Forgotten until this round completes, so any failure forces a full round next time.
    let previous = memory.remove(folder_id);
    let account_id = &token.account_id;
    let source = &token.source;
    let (status, examined) = session.status_or_examine(remote_name).await?;
    let compatibility = session.compatibility();
    let policy = compatibility.policy_key();
    let started = Instant::now();
    let skip_candidate = previous.filter(|previous| can_skip(Some(previous), &status, started));
    let (id, source_id, folder) = (account_id.clone(), source.clone(), folder_id.to_owned());
    // The fast path keeps the count it already reconciled and returns. A full
    // round writes it once, after its own UNSEEN search has settled it: writing
    // the STATUS number first would report a change twice on servers whose
    // STATUS stays stale, bumping the folder revision on rounds that changed
    // nothing.
    let (skip_written, skipped) = with_store(shared, token, move |service| {
        let Some(previous) = skip_candidate else {
            return Ok((None, None));
        };
        if !service
            .sent_identity_refresh_uids(&id, &source_id, &folder, policy)?
            .is_empty()
        {
            return Ok((None, None));
        }
        let rows = service.update_folder_counts(
            &id,
            &source_id,
            &folder,
            previous.effective_unseen,
            status.messages,
        )?;
        Ok((rows, Some(previous)))
    })
    .await?;
    if let Some(previous) = skipped {
        written(skip_written, changed)?;
        reconcile_cached_sent(shared, token, folder_id, changed).await?;
        if let Some(uid_validity) = status.uid_validity {
            let target = SyncTarget {
                account_id: account_id.clone(),
                mailbox_source_id: source.clone(),
                folder_id: folder_id.to_owned(),
                uid_validity,
            };
            *changed |= repair_identities(
                shared,
                token,
                session,
                target,
                memory,
                examined.is_none().then_some(remote_name),
            )
            .await?;
        }
        memory.insert(folder_id.to_owned(), previous);
        return Ok(());
    }

    let (mailbox, examined_unseen) = match examined {
        Some(ExaminedMailbox {
            mailbox,
            unseen_uids,
        }) => (mailbox, Some(unseen_uids)),
        None => (session.examine(remote_name).await?, None),
    };
    let target = SyncTarget {
        account_id: account_id.to_owned(),
        mailbox_source_id: source.to_owned(),
        folder_id: folder_id.to_owned(),
        uid_validity: mailbox.uid_validity,
    };
    *changed |= repair_identities(shared, token, session, target.clone(), memory, None).await?;
    let now = Utc::now();
    let window_start = (now.date_naive() - Duration::days(WINDOW_DAYS)).to_string();
    let global_window = shared.global_sync_window();
    let guard = target.clone();
    let account_id_for_window = account_id.to_owned();
    let today = now.date_naive();
    let (cursor, role, scheduled, effective_window, prev_stored_total, mut observation) =
        with_store(shared, token, move |service| {
            let Some(cursor) = service.ensure_generation(&guard, &window_start)? else {
                return Ok((None, None, false, global_window, None, Default::default()));
            };
            let role = service.folder_role(
                &guard.account_id,
                &guard.mailbox_source_id,
                &guard.folder_id,
            )?;
            let effective = service
                .get(&account_id_for_window)?
                .sync_window
                .unwrap_or(global_window);
            let prev_stored_total = service.synced_folder_total_count(&guard.folder_id)?;
            let mut scheduled = false;
            if cursor.created && effective != crate::settings::SyncWindow::Days30 {
                scheduled =
                    service.schedule_account_backfill(&account_id_for_window, effective, today)?;
            }
            let observation = crate::storage::backup::cleanup::evidence::Observation::begin(
                service.storage(),
                &guard,
                now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            )?;
            Ok((
                Some(cursor),
                role,
                scheduled,
                effective,
                prev_stored_total,
                observation,
            ))
        })
        .await?;
    let (Some(cursor), Some(role)) = (cursor, role) else {
        return Err(SyncError::Stale);
    };
    if scheduled {
        shared.emit_backfill_tasks();
    }
    if cursor.created {
        memory.reset_generation_history_state(folder_id);
    }
    let baseline_prev_total = if cursor.created {
        None
    } else {
        memory.effective_prev_total(folder_id, target.uid_validity, prev_stored_total)
    };
    // A new generation hides the old messages and resets coverage.
    *changed |= cursor.created;
    let since = NaiveDate::parse_from_str(&cursor.window_start, "%Y-%m-%d")
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
    let remote = session.search_since(since, mailbox).await?;
    let flagged = if mailbox.exists == Some(0) && remote.is_empty() {
        Vec::new()
    } else {
        let mut flagged_mailbox = mailbox;
        if !remote.is_empty() {
            flagged_mailbox.exists = None;
        }
        match session.search_flagged(flagged_mailbox).await {
            Ok(uids) => uids,
            // Servers that refuse FLAGGED search still sync the ordinary window.
            Err(ImapError::Rejected) => Vec::new(),
            Err(error) => return Err(error.into()),
        }
    };
    let status_has_own_unseen = examined_unseen.is_none();
    let pulls_unseen = pulls_historical_unseen(role);
    let mut unseen = match examined_unseen {
        Some(uids) => Some(uids),
        None if pulls_unseen && status.unseen > 0 => {
            if mailbox.exists == Some(0) && remote.is_empty() {
                Some(Vec::new())
            } else {
                let mut unseen_mailbox = mailbox;
                if !remote.is_empty() || !flagged.is_empty() {
                    unseen_mailbox.exists = None;
                }
                match session.search_unseen(unseen_mailbox).await {
                    Ok(uids) => Some(uids),
                    // Servers that refuse UNSEEN search still sync the ordinary
                    // window and keep the STATUS count as-is.
                    Err(ImapError::Rejected) => None,
                    Err(error) => return Err(error.into()),
                }
            }
        }
        None => None,
    };
    // Exclude stale matches before applying the historical unread limit. An
    // oversized UNSEEN result is useful as candidates after a UID recheck,
    // but it cannot establish counts or the state of cached unread messages.
    let unseen_is_reliable = match (&unseen, mailbox.exists) {
        (Some(uids), Some(exists)) if uids.len() > exists as usize => {
            let mut present = Vec::new();
            let mut rejected = false;
            for batch in uids.chunks(FLAGS_BATCH_SIZE) {
                match session.search_uids(batch, mailbox.uid_validity).await {
                    Ok(found) => present.extend(found),
                    // Servers that refuse UID SEARCH UID degrade the same way
                    // as refusing UNSEEN search: keep syncing the ordinary window.
                    Err(ImapError::Rejected) => {
                        rejected = true;
                        break;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            unseen = (!rejected).then_some(present);
            false
        }
        _ => true,
    };
    let effective_unseen = if unseen_is_reliable {
        unseen
            .as_ref()
            .and_then(|uids| u32::try_from(uids.len()).ok())
            .unwrap_or(status.unseen)
    } else if status_has_own_unseen {
        status.unseen
    } else {
        // The STATUS fallback derived `status.unseen` from the oversized UNSEEN
        // search itself; use the filtered candidate count and never exceed EXISTS.
        unseen
            .as_ref()
            .and_then(|uids| u32::try_from(uids.len()).ok())
            .unwrap_or(status.unseen)
            .min(mailbox.exists.unwrap_or(status.messages))
    };
    let (id, source_id, folder) = (
        account_id.to_owned(),
        source.to_owned(),
        folder_id.to_owned(),
    );
    written(
        with_store(shared, token, move |service| {
            service.update_folder_counts(
                &id,
                &source_id,
                &folder,
                effective_unseen,
                status.messages,
            )
        })
        .await?,
        changed,
    )?;
    let guard = target.clone();
    let cached = with_store(shared, token, move |service| service.cached_uids(&guard)).await?;
    let plan = plan_messages(
        &cursor,
        &cached,
        &remote,
        &flagged,
        unseen.as_deref(),
        pulls_unseen,
        unseen_is_reliable,
    );
    // Commit known disappearances before any new identity can release a local
    // snapshot against an already-removed server copy from this round.
    let guard = target.clone();
    let deleted = plan.deleted.clone();
    written(
        with_store(shared, token, move |service| {
            service.mark_deleted(&guard, &deleted)
        })
        .await?,
        changed,
    )?;
    let guard = target.clone();
    let capped = plan.capped;
    // Backfill is marked open for the round and closed at its end; only the
    // net coverage change between rounds matters to readers, checked below.
    let mut transient = false;
    written(
        with_store(shared, token, move |service| {
            service.begin_backfill(&guard, capped)
        })
        .await?,
        &mut transient,
    )?;

    // Mail above the highest UID seen so far arrived since then: UIDs only grow
    // within a generation. A new generation (first sync, rebuilt folder) has
    // nothing to compare with, and neither has one whose first round stored
    // nothing, so all their mail counts as already there.
    let arrived_after = (!cursor.created && (cursor.backfill_done || cursor.highest_uid > 0))
        .then_some(cursor.highest_uid);
    let arrival_since = (now - Duration::hours(NEW_MAIL_MAX_AGE_HOURS))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut watermark =
        ContiguousUidWatermark::new(cursor.highest_uid, &cached, &plan.deleted, &plan.fetch);
    let mut persisted_highest_uid = cursor.highest_uid;
    if watermark.highest_uid > persisted_highest_uid {
        let sealed = watermark.highest_uid;
        let guard = target.clone();
        written(
            with_store(shared, token, move |service| {
                service.store_message_batch(&guard, &[], sealed)
            })
            .await?,
            changed,
        )?;
        persisted_highest_uid = sealed;
    }
    let mut stored_new_count: usize = 0;
    for batch in plan.fetch.chunks(HEADER_BATCH_SIZE) {
        let headers = session.fetch_headers(batch).await?;
        let fetched: HashSet<u32> = headers.iter().map(|header| header.uid).collect();
        let missing: Vec<u32> = batch
            .iter()
            .copied()
            .filter(|uid| !fetched.contains(uid))
            .collect();
        let records: Vec<_> = headers
            .iter()
            .map(|header| parse_header(header, now, compatibility))
            .collect();
        let batch_record_count = records.len();
        let committed_new_uids: Vec<u32> = arrived_after
            .map(|after| {
                records
                    .iter()
                    .map(|record| record.uid)
                    .filter(|uid| *uid > after)
                    .collect()
            })
            .unwrap_or_default();
        let batch_stored = StoredMail::count(
            &records,
            arrived_after.map(|after| move |record: &MessageRecord| record.uid > after),
            &arrival_since,
        );
        let safe_highest = watermark.record_stored(records.iter().map(|record| record.uid));
        let guard = target.clone();
        let since = arrival_since.clone();
        let (stored_rows, batch_arrivals, batch_rule_effects) =
            with_store(shared, token, move |service| {
                let rows = service.store_message_batch(&guard, &records, safe_highest)?;
                let mut rule_effects = crate::storage::rules::IncomingRuleEffects::default();
                let arrivals = if rows.is_some() && !committed_new_uids.is_empty() {
                    rule_effects =
                        service.apply_incoming_rules_to_uids(&guard, &committed_new_uids, now);
                    service.new_arrivals(&guard, &committed_new_uids, &since)?
                } else {
                    Vec::new()
                };
                Ok((rows, arrivals, rule_effects))
            })
            .await?;
        written(stored_rows, changed)?;
        round.stored.add(batch_stored);
        stored_new_count = stored_new_count.saturating_add(batch_record_count);
        if !batch_rule_effects.suppress_notification_ids.is_empty() {
            round
                .rule_effects
                .suppress_notification_ids
                .extend(batch_rule_effects.suppress_notification_ids.iter().cloned());
        }
        shared.emit_rule_effects(&batch_rule_effects);
        persisted_highest_uid = persisted_highest_uid.max(safe_highest);
        if !batch_arrivals.is_empty() {
            let needs_resort = round
                .arrivals
                .last()
                .zip(batch_arrivals.first())
                .is_some_and(|(prev, next)| prev.received_at < next.received_at);
            round.arrivals.extend(batch_arrivals);
            if needs_resort {
                round
                    .arrivals
                    .sort_by(|a, b| b.received_at.cmp(&a.received_at));
            }
        }
        // A concurrent expunge or stale search result can leave a UID in the
        // plan that the selected folder can no longer fetch. Recheck only the
        // missing UIDs so they do not hold up the remaining batches, and only
        // advance `highest_uid` past them once disappearance is confirmed.
        if !missing.is_empty() {
            if !session
                .search_uids(&missing, mailbox.uid_validity)
                .await?
                .is_empty()
            {
                return Err(
                    ImapError::Mailbox("header fetch omitted existing messages".into()).into(),
                );
            }
            let after_expunge = watermark.record_expunged(missing);
            if after_expunge > persisted_highest_uid {
                let guard = target.clone();
                written(
                    with_store(shared, token, move |service| {
                        service.store_message_batch(&guard, &[], after_expunge)
                    })
                    .await?,
                    changed,
                )?;
                persisted_highest_uid = after_expunge;
            }
        }
    }

    // Existing cached UIDs normally refresh only flags. Repair their identity
    // once per policy version, even when STATUS is unchanged or mail is older
    // than the ordinary sync window. The second selection follows any UIDVALIDITY
    // reset/new-header writes above, so it cannot repair the previous generation.
    let guard = target.clone();
    let refresh = with_store(shared, token, move |service| {
        service.sent_identity_refresh_uids(
            &guard.account_id,
            &guard.mailbox_source_id,
            &guard.folder_id,
            policy,
        )
    })
    .await?;
    if !refresh.is_empty() {
        let headers = session.fetch_headers(&refresh).await?;
        let records: Vec<_> = headers
            .iter()
            .map(|header| parse_header(header, now, compatibility))
            .collect();
        let guard = target.clone();
        written(
            with_store(shared, token, move |service| {
                service.store_sent_identity_batch(&guard, &records, &refresh, policy)
            })
            .await?,
            changed,
        )?;
    }

    // Best effort: a server that answers a flags fetch with no data at all (2925)
    // must not fail the folder every round and keep the account reconnecting.
    // Those mails keep their last known state; the round still completes and the
    // next one tries again.
    round.unresolved_flags = refresh_cached_flags(
        shared,
        token,
        session,
        &target,
        &plan.refresh_flags,
        &mut observation,
        changed,
    )
    .await?;
    let remote_total = mailbox.exists.unwrap_or(status.messages);
    let local_present = u32::try_from(
        cached
            .len()
            .saturating_sub(plan.deleted.len())
            .saturating_add(stored_new_count),
    )
    .unwrap_or(u32::MAX);
    let deficit = remote_total.saturating_sub(local_present);
    let hot_fetched = u32::try_from(stored_new_count).unwrap_or(u32::MAX);
    let desired = effective_window
        .target_date(today)
        .map(|date| date.to_string())
        .unwrap_or_else(|| "all".into());
    let effective_covered = cursor
        .history_covered_since
        .as_deref()
        .unwrap_or(&cursor.window_start);
    let unhidden_jump =
        baseline_prev_total.is_some_and(|prev| remote_total.saturating_sub(prev) > hot_fetched);
    let all_window_deficit = desired == "all" && deficit > 0;
    let should_reopen_gap = !cursor.created
        && !capped
        && !matches!(role, FolderRole::Junk | FolderRole::Trash)
        && effective_window != crate::settings::SyncWindow::Days30
        && matches!(cursor.history_state.as_str(), "idle" | "completed")
        && !crate::storage::messages::covers_date(&cursor.window_start, &desired)
        && crate::storage::messages::covers_date(effective_covered, &desired)
        && deficit > 0
        && (unhidden_jump || all_window_deficit)
        && memory.can_probe_history_gap(folder_id, target.uid_validity, deficit);
    let uid_validity = target.uid_validity;
    let global_window_at_finish = shared.global_sync_window();
    let guard = target;
    let (finish_rows, reopen_outcome) = with_store(shared, token, move |service| {
        let rows = service.finish_backfill(&guard, capped)?;
        let outcome = if should_reopen_gap && rows.is_some() {
            let latest_window = service
                .get(&guard.account_id)?
                .sync_window
                .unwrap_or(global_window_at_finish);
            service.reopen_folder_backfill_for_unhidden_history(&guard, latest_window, today)?
        } else {
            crate::storage::messages::ReopenHistoryOutcome::Ignored
        };
        if rows.is_some() {
            observation.finish_imap(service.storage(), &guard, capped, &remote)?;
        }
        Ok((rows, outcome))
    })
    .await?;
    written(finish_rows, &mut transient)?;
    memory.clear_unsettled_prev_total(folder_id);
    if should_reopen_gap {
        match reopen_outcome {
            crate::storage::messages::ReopenHistoryOutcome::Reopened => {
                memory.record_history_gap_probed(folder_id.to_owned(), uid_validity, deficit);
                shared.emit_backfill_tasks();
            }
            crate::storage::messages::ReopenHistoryOutcome::Ignored => {
                memory.record_history_gap_probed(folder_id.to_owned(), uid_validity, deficit);
            }
            crate::storage::messages::ReopenHistoryOutcome::Deferred => {}
        }
    }
    *changed |= !cursor.backfill_done || cursor.window_capped != capped;
    reconcile_cached_sent(shared, token, folder_id, changed).await?;
    memory.insert(
        folder_id.to_owned(),
        StatusSnapshot {
            status,
            effective_unseen,
            reconciled_at: started,
        },
    );
    Ok(())
}

async fn refresh_cached_flags(
    shared: &std::sync::Arc<Shared>,
    token: &WorkerToken,
    session: &mut Session,
    target: &SyncTarget,
    uids: &[u32],
    observation: &mut crate::storage::backup::cleanup::evidence::Observation,
    changed: &mut bool,
) -> Result<usize, SyncError> {
    let mut unresolved = 0;
    for batch in uids.chunks(FLAGS_BATCH_SIZE) {
        let present = match session.fetch_flags(batch).await {
            Ok(flags) => {
                let fetched: HashSet<u32> = flags.iter().map(|(uid, _)| *uid).collect();
                observation.flags(batch, &flags);
                store_flags(shared, token, target, flags, changed).await?;
                let missing: Vec<u32> = batch
                    .iter()
                    .copied()
                    .filter(|uid| !fetched.contains(uid))
                    .collect();
                if missing.is_empty() {
                    continue;
                }

                // FETCH can omit a UID that was expunged since enumeration. Confirm
                // disappearance in the selected folder before changing local state.
                let present = session.search_uids(&missing, target.uid_validity).await?;
                let gone: Vec<u32> = missing
                    .into_iter()
                    .filter(|uid| present.binary_search(uid).is_err())
                    .collect();
                if !gone.is_empty() {
                    let guard = target.clone();
                    written(
                        with_store(shared, token, move |service| {
                            service.mark_deleted(&guard, &gone)
                        })
                        .await?,
                        changed,
                    )?;
                }
                present
            }
            Err(ImapError::Rejected) => {
                // Some servers (e.g. Feishu / go-imap) reply with tagged NO to
                // `UID FETCH <batch> (UID FLAGS)` when a batch contains an expunged
                // UID. Confirm which UIDs remain present and only recover when at
                // least one UID disappeared.
                let rejected_command = session.take_rejected_command();
                let present = session.search_uids(batch, target.uid_validity).await?;
                let gone: Vec<u32> = batch
                    .iter()
                    .copied()
                    .filter(|uid| present.binary_search(uid).is_err())
                    .collect();
                if gone.is_empty() {
                    session.restore_rejected_command(rejected_command);
                    return Err(ImapError::Rejected.into());
                }
                let guard = target.clone();
                written(
                    with_store(shared, token, move |service| {
                        service.mark_deleted(&guard, &gone)
                    })
                    .await?,
                    changed,
                )?;
                present
            }
            Err(error) => return Err(error.into()),
        };

        for retry in present.chunks(FLAGS_RETRY_BATCH_SIZE) {
            let (expected, flags) = match session.retry_flags(retry).await {
                Ok(flags) => (retry.to_vec(), flags),
                Err(ImapError::Rejected) => {
                    let rejected_command = session.take_rejected_command();
                    let still_present = session.search_uids(retry, target.uid_validity).await?;
                    let newly_gone: Vec<u32> = retry
                        .iter()
                        .copied()
                        .filter(|uid| still_present.binary_search(uid).is_err())
                        .collect();
                    if newly_gone.is_empty() {
                        session.restore_rejected_command(rejected_command);
                        return Err(ImapError::Rejected.into());
                    }
                    let guard = target.clone();
                    written(
                        with_store(shared, token, move |service| {
                            service.mark_deleted(&guard, &newly_gone)
                        })
                        .await?,
                        changed,
                    )?;
                    if still_present.is_empty() {
                        continue;
                    }
                    let flags = session.retry_flags(&still_present).await?;
                    (still_present, flags)
                }
                Err(error) => return Err(error.into()),
            };
            let fetched: HashSet<u32> = flags.iter().map(|(uid, _)| *uid).collect();
            observation.flags(&expected, &flags);
            unresolved += expected.iter().filter(|uid| !fetched.contains(uid)).count();
            store_flags(shared, token, target, flags, changed).await?;
        }
    }
    Ok(unresolved)
}

async fn store_flags(
    shared: &std::sync::Arc<Shared>,
    token: &WorkerToken,
    target: &SyncTarget,
    flags: Vec<(u32, Vec<String>)>,
    changed: &mut bool,
) -> Result<(), SyncError> {
    let guard = target.clone();
    written(
        with_store(shared, token, move |service| {
            service.apply_flags(&guard, &flags)
        })
        .await?,
        changed,
    )
}

async fn reconcile_cached_sent(
    shared: &std::sync::Arc<Shared>,
    token: &WorkerToken,
    folder: &str,
    changed: &mut bool,
) -> Result<(), SyncError> {
    let (account, source, folder) = (
        token.account_id.clone(),
        token.source.clone(),
        folder.to_owned(),
    );
    written(
        with_store(shared, token, move |service| {
            service.reconcile_sent_folder(&account, &source, &folder)
        })
        .await?,
        changed,
    )
}

struct ContiguousUidWatermark {
    highest_uid: u32,
    resolved_above_cursor: BTreeSet<u32>,
    pending_above_cursor: BTreeSet<u32>,
}

impl ContiguousUidWatermark {
    fn new(
        initial_highest: u32,
        cached: &[CachedMessage],
        deleted: &[u32],
        planned_fetch: &[u32],
    ) -> Self {
        let deleted_set: HashSet<u32> = deleted.iter().copied().collect();
        let resolved_above_cursor = cached
            .iter()
            .map(|item| item.uid)
            .filter(|uid| *uid > initial_highest && !deleted_set.contains(uid))
            .collect();
        let pending_above_cursor = planned_fetch
            .iter()
            .copied()
            .filter(|uid| *uid > initial_highest)
            .collect();
        let mut watermark = Self {
            highest_uid: initial_highest,
            resolved_above_cursor,
            pending_above_cursor,
        };
        watermark.recompute();
        watermark
    }

    fn record_stored(&mut self, uids: impl IntoIterator<Item = u32>) -> u32 {
        for uid in uids {
            if uid > self.highest_uid {
                self.pending_above_cursor.remove(&uid);
                self.resolved_above_cursor.insert(uid);
            }
        }
        self.recompute()
    }

    fn record_expunged(&mut self, uids: impl IntoIterator<Item = u32>) -> u32 {
        for uid in uids {
            if uid > self.highest_uid {
                self.pending_above_cursor.remove(&uid);
                self.resolved_above_cursor.insert(uid);
            }
        }
        self.recompute()
    }

    fn recompute(&mut self) -> u32 {
        let resolved_max = match self.pending_above_cursor.first().copied() {
            Some(first_pending) => self
                .resolved_above_cursor
                .range(..first_pending)
                .next_back()
                .copied(),
            None => self.resolved_above_cursor.last().copied(),
        };
        if let Some(next_high) = resolved_max.filter(|uid| *uid > self.highest_uid) {
            self.highest_uid = next_high;
            if let Some(above) = next_high.checked_add(1) {
                self.resolved_above_cursor = self.resolved_above_cursor.split_off(&above);
            } else {
                self.resolved_above_cursor.clear();
            }
        }
        self.highest_uid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor() -> FolderSyncCursor {
        FolderSyncCursor {
            uid_validity: 42,
            window_start: "2026-09-18".into(),
            window_capped: false,
            backfill_done: false,
            highest_uid: 0,
            updated_at: "2026-10-18T00:00:00.000Z".into(),
            created: false,
            history_target_date: None,
            history_covered_since: None,
            history_cursor_before: None,
            history_fetched: 0,
            history_total: None,
            history_state: "idle".into(),
            history_failure_code: None,
        }
    }

    fn status(messages: u32, unseen: u32, uid_next: Option<u32>) -> FolderStatus {
        FolderStatus {
            messages,
            unseen,
            uid_next,
            uid_validity: Some(7),
            highest_modseq: None,
        }
    }

    fn cached(uid: u32, received_at: &str, is_read: bool, is_flagged: bool) -> CachedMessage {
        CachedMessage {
            uid,
            received_at: received_at.into(),
            is_read,
            is_flagged,
            is_draft: false,
            is_replied: false,
            is_forwarded: false,
        }
    }

    #[test]
    fn unchanged_status_skips_until_the_next_full_round() {
        let start = Instant::now();
        let snapshot = StatusSnapshot {
            status: status(10, 2, Some(11)),
            effective_unseen: 0,
            reconciled_at: start,
        };
        assert!(can_skip(
            Some(&snapshot),
            &status(10, 2, Some(11)),
            start + std::time::Duration::from_secs(60)
        ));
        assert!(
            !can_skip(
                Some(&snapshot),
                &status(10, 2, Some(11)),
                start + FULL_RECONCILE_INTERVAL
            ),
            "a full round is due every ten minutes"
        );
        assert!(
            !can_skip(None, &status(10, 2, Some(11)), start),
            "the first round is always full"
        );
    }

    #[test]
    fn any_status_change_or_missing_uidnext_forces_a_full_round() {
        let start = Instant::now();
        let snapshot = StatusSnapshot {
            status: status(10, 2, Some(11)),
            effective_unseen: 2,
            reconciled_at: start,
        };
        for changed in [
            status(11, 2, Some(12)),
            status(10, 1, Some(11)),
            status(10, 2, Some(12)),
        ] {
            assert!(!can_skip(Some(&snapshot), &changed, start));
        }
        let mut other_generation = status(10, 2, Some(11));
        other_generation.uid_validity = Some(8);
        assert!(!can_skip(Some(&snapshot), &other_generation, start));

        let without_uidnext = StatusSnapshot {
            status: status(10, 2, None),
            effective_unseen: 2,
            reconciled_at: start,
        };
        assert!(
            !can_skip(Some(&without_uidnext), &status(10, 2, None), start),
            "an arrival plus an expunge is invisible without UIDNEXT"
        );
    }

    #[test]
    fn initial_sync_uses_actual_uids_in_descending_order() {
        let plan = plan_messages(&cursor(), &[], &[2, 98, 4, 98], &[], None, true, true);
        assert_eq!(plan.fetch, [98, 4, 2]);
        assert!(plan.refresh_flags.is_empty());
        assert!(plan.deleted.is_empty());
        assert!(!plan.capped);
    }

    #[test]
    fn incremental_plan_does_not_skip_holes_below_the_high_water_mark() {
        let mut cursor = cursor();
        cursor.highest_uid = 100;
        let cached = vec![cached(100, "2026-10-17T00:00:00.000Z", true, false)];
        let plan = plan_messages(&cursor, &cached, &[99, 100, 101], &[], None, true, true);
        assert_eq!(plan.fetch, [101, 99]);
        assert_eq!(plan.refresh_flags, [100]);
    }

    #[test]
    fn capped_selection_never_implies_deletion_of_unselected_remote_mail() {
        let remote: Vec<_> = (1..=1001).collect();
        let cached = vec![cached(1, "2026-10-17T00:00:00.000Z", true, false)];
        let plan = plan_messages(&cursor(), &cached, &remote, &[], None, true, true);
        assert!(plan.capped);
        assert_eq!(plan.fetch.len(), WINDOW_LIMIT);
        assert_eq!(plan.fetch.first(), Some(&1001));
        assert_eq!(plan.fetch.last(), Some(&2));
        assert!(plan.deleted.is_empty());
    }

    #[test]
    fn deletion_only_reconciles_the_successfully_enumerated_window() {
        let cached = vec![
            cached(1, "2026-09-17T23:59:59.999Z", true, false),
            cached(2, "2026-09-18T00:00:00.000Z", true, false),
            cached(3, "2026-10-17T00:00:00.000Z", true, false),
        ];
        let plan = plan_messages(&cursor(), &cached, &[3], &[], None, true, true);
        assert_eq!(plan.deleted, [2]);
        assert_eq!(plan.refresh_flags, [3]);
        assert_eq!(
            plan_messages(&cursor(), &cached, &[], &[], None, true, true).deleted,
            [2, 3]
        );
    }

    #[test]
    fn generation_change_uses_only_the_new_generations_cache() {
        // The store switches the generation and supplies no old present rows.
        let mut cursor = cursor();
        cursor.uid_validity = 43;
        let plan = plan_messages(&cursor, &[], &[1, 2], &[], None, true, true);
        assert_eq!(plan.fetch, [2, 1]);
        assert!(plan.deleted.is_empty());
    }

    #[test]
    fn flagged_messages_outside_the_date_window_are_fetched_bounded_and_refreshed_on_unstar() {
        let cached = vec![
            cached(5, "2026-08-01T00:00:00.000Z", true, true),
            cached(10, "2026-08-10T00:00:00.000Z", true, true),
            cached(100, "2026-10-17T00:00:00.000Z", true, false),
        ];
        // UID 5 was unstarred remotely (no longer in flagged_uids), UID 10 is still
        // starred, UID 20 is a newly discovered historical star outside the date window.
        let plan = plan_messages(
            &cursor(),
            &cached,
            &[100, 101],
            &[10, 20, 100],
            None,
            true,
            true,
        );
        assert_eq!(plan.fetch, [101, 20]);
        assert_eq!(plan.refresh_flags, [100, 10, 5]);
        assert!(
            plan.deleted.is_empty(),
            "unstarring an older message must never treat it as deleted"
        );
        assert!(!plan.capped);

        // Historical stars beyond FLAGGED_WINDOW_LIMIT keep the newest ones without
        // marking the ordinary date window as capped.
        let many_flagged: Vec<u32> = (1..=(FLAGGED_WINDOW_LIMIT as u32 + 25)).collect();
        let bounded = plan_messages(&cursor(), &[], &[10_000], &many_flagged, None, true, true);
        assert_eq!(bounded.fetch.len(), 1 + FLAGGED_WINDOW_LIMIT);
        assert_eq!(bounded.fetch.first(), Some(&10_000));
        assert_eq!(bounded.fetch.last(), Some(&26));
        assert!(!bounded.capped);
    }

    #[test]
    fn unseen_messages_outside_the_window_are_fetched_bounded_only_for_eligible_roles() {
        for role in [FolderRole::Inbox, FolderRole::Archive, FolderRole::Other] {
            assert!(pulls_historical_unseen(role), "{role:?}");
        }
        for role in [
            FolderRole::Sent,
            FolderRole::Drafts,
            FolderRole::Junk,
            FolderRole::Trash,
        ] {
            assert!(!pulls_historical_unseen(role), "{role:?}");
        }

        let many_unseen: Vec<u32> = (1..=(UNSEEN_WINDOW_LIMIT as u32 + 30)).collect();
        let eligible = plan_messages(
            &cursor(),
            &[],
            &[10_000],
            &[],
            Some(&many_unseen),
            true,
            true,
        );
        assert_eq!(eligible.fetch.len(), 1 + UNSEEN_WINDOW_LIMIT);
        assert_eq!(eligible.fetch.first(), Some(&10_000));
        assert_eq!(eligible.fetch.last(), Some(&31));
        assert!(!eligible.capped);

        let skipped = plan_messages(
            &cursor(),
            &[],
            &[10_000],
            &[],
            Some(&many_unseen),
            false,
            true,
        );
        assert_eq!(skipped.fetch, [10_000]);
        assert!(!skipped.capped);
    }

    #[test]
    fn cached_out_of_window_unread_messages_refresh_flags_bounded_without_false_deletion() {
        let mut cached_rows: Vec<CachedMessage> = (1..=(UNSEEN_WINDOW_LIMIT as u32 + 10))
            .map(|uid| cached(uid, "2026-08-01T00:00:00.000Z", false, false))
            .collect();
        // Already-read historical mail stays quiet unless the server marks it unread again;
        // an in-window unread message confirmed gone by SEARCH SINCE goes only to `deleted`.
        cached_rows.push(cached(9_000, "2026-08-05T00:00:00.000Z", true, false));
        cached_rows.push(cached(9_001, "2026-08-06T00:00:00.000Z", true, false));
        cached_rows.push(cached(9_500, "2026-10-10T00:00:00.000Z", false, false));

        // Even when remote UNSEEN drops to empty (read or deleted remotely), cached
        // out-of-window unread messages stay in refresh_flags up to UNSEEN_WINDOW_LIMIT
        // and are never treated as deleted merely for being older than window_start.
        let plan = plan_messages(
            &cursor(),
            &cached_rows,
            &[10_000],
            &[],
            Some(&[9_001]),
            true,
            true,
        );
        assert_eq!(plan.fetch, [10_000]);
        assert_eq!(plan.deleted, [9_500]);
        assert_eq!(plan.refresh_flags.len(), 1 + UNSEEN_WINDOW_LIMIT);
        assert_eq!(plan.refresh_flags[0], 9_001);
        assert_eq!(
            plan.refresh_flags[1],
            (UNSEEN_WINDOW_LIMIT as u32) + 10,
            "newest cached unread rows refresh first"
        );
        assert_eq!(plan.refresh_flags.last(), Some(&11));
        assert!(!plan.refresh_flags.contains(&9_000));
        assert!(!plan.refresh_flags.contains(&9_500));

        // A cached row the search still reports unread needs no flag fetch; one it
        // dropped, and one the cache holds as read that is unread again, do.
        let settled = vec![
            cached(9_010, "2026-08-07T00:00:00.000Z", false, false),
            cached(9_011, "2026-08-08T00:00:00.000Z", false, false),
            cached(9_012, "2026-08-09T00:00:00.000Z", true, false),
        ];
        let narrowed = plan_messages(
            &cursor(),
            &settled,
            &[10_000],
            &[],
            Some(&[9_010, 9_012]),
            true,
            true,
        );
        assert_eq!(narrowed.refresh_flags, [9_012, 9_011]);
        assert_eq!(narrowed.fetch, [10_000]);

        // When UNSEEN is unreliable (e.g. an oversized search reduced to live
        // UIDs), a cached unread row still present in the candidate list must
        // still refresh flags because its unread state is unverified.
        let unreliable = plan_messages(
            &cursor(),
            &settled,
            &[10_000],
            &[],
            Some(&[9_010, 9_012]),
            true,
            false,
        );
        assert_eq!(unreliable.refresh_flags, [9_012, 9_011, 9_010]);
        assert_eq!(unreliable.fetch, [10_000]);

        // Non-unread roles do not refresh cached out-of-window unread rows either.
        let non_unread = plan_messages(&cursor(), &cached_rows, &[10_000], &[], None, false, true);
        assert!(non_unread.refresh_flags.is_empty());
        assert_eq!(non_unread.deleted, [9_500]);
    }

    #[test]
    fn descending_batches_keep_highest_uid_contiguous_until_lower_gaps_resolve() {
        let mut cur = cursor();
        cur.highest_uid = 100;
        let remote: Vec<u32> = (101..=550).collect();
        let plan = plan_messages(&cur, &[], &remote, &[], None, true, true);
        assert_eq!(plan.fetch.first(), Some(&550));
        assert_eq!(plan.fetch.last(), Some(&101));

        let chunks: Vec<&[u32]> = plan.fetch.chunks(HEADER_BATCH_SIZE).collect();
        assert_eq!(chunks.len(), 3);
        let mut wm = ContiguousUidWatermark::new(cur.highest_uid, &[], &plan.deleted, &plan.fetch);

        // Batch 1 stores newest UIDs 351..=550 first, but 101..=350 are still pending,
        // so `highest_uid` stays at 100 rather than leaping to 550.
        assert_eq!(wm.record_stored(chunks[0].iter().copied()), 100);
        assert_eq!(wm.record_stored(chunks[1].iter().copied()), 100);

        // Simulate a server omitting UID 120 in the final batch 101..=150:
        // stored 101..=119 advance `highest_uid` to 119; only once 120 is confirmed
        // expunged does `highest_uid` seal all the way to 550.
        assert_eq!(
            wm.record_stored(chunks[2].iter().copied().filter(|uid| *uid != 120)),
            119
        );
        assert_eq!(wm.record_expunged([120]), 550);
    }

    #[test]
    fn interrupted_round_resumes_from_cached_upper_batch_and_seals_watermark() {
        let mut cur = cursor();
        cur.highest_uid = 100;
        let cached_upper: Vec<CachedMessage> = (351..=550)
            .map(|uid| cached(uid, "2026-03-20", false, false))
            .collect();
        let remote: Vec<u32> = (101..=550).collect();

        // Next round sees 351..=550 already cached while `highest_uid` remained 100,
        // so `arrived_after` is still 100 for the missing 101..=350 range.
        let plan = plan_messages(&cur, &cached_upper, &remote, &[], None, true, true);
        assert_eq!(plan.fetch.len(), 250);
        assert_eq!(plan.fetch.first(), Some(&350));
        assert_eq!(plan.fetch.last(), Some(&101));

        let mut wm =
            ContiguousUidWatermark::new(cur.highest_uid, &cached_upper, &plan.deleted, &plan.fetch);
        let chunks: Vec<&[u32]> = plan.fetch.chunks(HEADER_BATCH_SIZE).collect();
        assert_eq!(chunks.len(), 2);
        assert_eq!(wm.record_stored(chunks[0].iter().copied()), 100);
        assert_eq!(wm.record_stored(chunks[1].iter().copied()), 550);
    }

    #[test]
    fn expunged_top_uid_and_u32_max_advance_watermark_without_overflow() {
        let mut wm = ContiguousUidWatermark::new(100, &[], &[], &[105, 101]);
        assert_eq!(wm.record_expunged([105]), 100);
        assert_eq!(wm.record_stored([101]), 105);

        let mut max_wm = ContiguousUidWatermark::new(u32::MAX - 2, &[], &[], &[u32::MAX]);
        assert_eq!(max_wm.record_stored([u32::MAX]), u32::MAX);
        assert_eq!(max_wm.record_expunged([u32::MAX]), u32::MAX);

        let mut expunged_max = ContiguousUidWatermark::new(u32::MAX - 1, &[], &[], &[u32::MAX]);
        assert_eq!(expunged_max.record_expunged([u32::MAX]), u32::MAX);
    }

    #[test]
    fn can_skip_detects_highest_modseq_changes_even_when_counts_are_unchanged() {
        let now = Instant::now();
        let mut base = status(10, 3, Some(100));
        base.highest_modseq = Some(500);
        let snapshot = StatusSnapshot {
            status: base,
            reconciled_at: now,
            effective_unseen: 3,
        };
        // Identical HIGHESTMODSEQ and counts within reconcile window can skip.
        assert!(can_skip(Some(&snapshot), &base, now));

        // Cross-client flag/read swap leaves MESSAGES and UNSEEN identical,
        // but advances HIGHESTMODSEQ: must NOT skip.
        let mut advanced = base;
        advanced.highest_modseq = Some(501);
        assert!(!can_skip(Some(&snapshot), &advanced, now));

        // Transition from None -> Some(modseq) also forces a check.
        let none_snapshot = StatusSnapshot {
            status: status(10, 3, Some(100)),
            reconciled_at: now,
            effective_unseen: 3,
        };
        assert!(!can_skip(Some(&none_snapshot), &base, now));
    }
}
