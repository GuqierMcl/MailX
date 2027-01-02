//! Background historical backfill engine for IMAP and EWS folders.
//!
//! Hot-window synchronization (the most recent 30 days plus all starred mail)
//! always takes priority; historical backfill runs inside the account's existing
//! sync worker between hot rounds and on its connection, yielding immediately on
//! IDLE or manual wake, without emitting new-mail notifications or turning
//! sidebar account spinners on.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{DateTime, Duration as ChronoDuration, NaiveDate, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{
    ews, graph,
    headers::parse_header,
    held::HeldSession,
    manager::{
        self, Outcome, Shared, SyncError, SyncFailure, SyncFailureCode, SyncWake, WorkerToken,
        with_store,
    },
};
use crate::{
    AppError, ErrorCode,
    accounts::sync_plan::PlanError,
    diagnostics::ImapLoginChannel,
    ews::{EwsClient, EwsItem},
    imap::{ImapError, Session},
    storage::{
        ews::UID_VALIDITY as EWS_UID_VALIDITY,
        graph::UID_VALIDITY as GRAPH_UID_VALIDITY,
        messages::{BackfillFolderJob, SyncTarget},
    },
};

const BACKFILL_BATCH_SIZE: usize = 200;
const BACKFILL_SLICE_BUDGET: Duration = Duration::from_secs(60);
const REVISION_BUMP_INTERVAL: Duration = Duration::from_secs(2);

struct RevisionThrottle<'a> {
    shared: &'a Arc<Shared>,
    token: &'a WorkerToken,
    folder_id: &'a str,
    last_bump: Option<Instant>,
    pending: bool,
}

impl<'a> RevisionThrottle<'a> {
    fn new(shared: &'a Arc<Shared>, token: &'a WorkerToken, folder_id: &'a str) -> Self {
        Self {
            shared,
            token,
            folder_id,
            last_bump: None,
            pending: false,
        }
    }

    fn record(&mut self) {
        if self
            .last_bump
            .is_none_or(|last| last.elapsed() >= REVISION_BUMP_INTERVAL)
        {
            self.shared.bump_folder_revision(self.token, self.folder_id);
            self.last_bump = Some(Instant::now());
            self.pending = false;
        } else {
            self.pending = true;
        }
    }

    fn flush(&mut self) {
        if self.pending {
            self.shared.bump_folder_revision(self.token, self.folder_id);
            self.last_bump = Some(Instant::now());
            self.pending = false;
        }
    }
}

impl Drop for RevisionThrottle<'_> {
    fn drop(&mut self) {
        self.flush();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum BackfillPhase {
    Running,
    Paused,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum BackfillControlAction {
    Pause,
    Resume,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountBackfillTask {
    pub account_id: String,
    pub phase: BackfillPhase,
    pub target_date: Option<String>,
    pub covered_since: Option<String>,
    #[ts(type = "number")]
    pub fetched: u32,
    #[ts(type = "number | null")]
    pub total: Option<u32>,
    pub active_folder_name: Option<String>,
    pub failure: Option<SyncFailure>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BackfillTurn {
    Done,
    Interrupted,
    ContinueSoon,
}

pub(super) enum FolderTurn {
    Completed,
    Stopped,
    Interrupted,
    ContinueSoon,
}

fn job_target(job: &BackfillFolderJob) -> SyncTarget {
    SyncTarget {
        account_id: job.account_id.clone(),
        mailbox_source_id: job.mailbox_source_id.clone(),
        folder_id: job.folder_id.clone(),
        uid_validity: job.uid_validity,
    }
}

fn failure_code_from_error(error: SyncError) -> Option<SyncFailureCode> {
    match manager::from_sync_error(error) {
        Outcome::Blocked(f) | Outcome::Transient(f) | Outcome::Partial(f) => Some(f.code),
        Outcome::OAuthRejected => Some(SyncFailureCode::Protocol),
        Outcome::Synced | Outcome::Gone => None,
    }
}

fn parse_date_field(value: &str) -> Result<NaiveDate, SyncError> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible).into())
}

fn date_utc_start(date: NaiveDate) -> Result<DateTime<Utc>, SyncError> {
    Ok(date
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?
        .and_utc())
}

async fn next_job(
    shared: &Arc<Shared>,
    token: &WorkerToken,
) -> Result<Option<BackfillFolderJob>, SyncError> {
    let account = token.account_id.clone();
    let source = token.source.clone();
    with_store(shared, token, move |service| {
        service.next_backfill_folder(&account, &source)
    })
    .await
}

async fn record_failure(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    job: &BackfillFolderJob,
    code: SyncFailureCode,
) {
    let target = job_target(job);
    let _ = with_store(shared, token, move |service| {
        service.fail_backfill_folder(&target, code)
    })
    .await;
    shared.emit_backfill_tasks();
}

/// Runs up to `BACKFILL_SLICE_BUDGET` of historical backfill for the account
/// between hot rounds. Returns cleanly without opening a network connection
/// when no folder is queued.
pub(super) async fn run_budgeted(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    wake: &SyncWake,
    held: &mut Option<HeldSession>,
) -> BackfillTurn {
    let first = match next_job(shared, token).await {
        Ok(Some(job)) => job,
        Ok(None) | Err(SyncError::Stale | SyncError::Closed) => return BackfillTurn::Done,
        Err(error) => {
            let _ = error;
            return BackfillTurn::Done;
        }
    };
    if wake.has_pending_hot_wake() {
        return BackfillTurn::Interrupted;
    }
    if token.is_ews() {
        run_ews(shared, token, wake, first).await
    } else if token.is_graph() {
        run_graph(shared, token, wake, first).await
    } else {
        run_imap(shared, token, wake, held, first).await
    }
}

async fn run_imap(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    wake: &SyncWake,
    held: &mut Option<HeldSession>,
    first: BackfillFolderJob,
) -> BackfillTurn {
    let connection = match held.take() {
        Some(connection) => Some(connection),
        None => connect_imap(shared, token, &first).await,
    };
    let Some(connection) = connection else {
        return BackfillTurn::Done;
    };
    let (turn, reusable) = read_imap_history(shared, token, wake, connection, first).await;
    *held = reusable;
    turn
}

/// Signs in for the backfill when the last round left no connection. A failure
/// is recorded on the waiting job.
async fn connect_imap(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    first: &BackfillFolderJob,
) -> Option<HeldSession> {
    let id = token.account_id.clone();
    let failed = match with_store(shared, token, move |service| Ok(service.sync_plan(&id))).await {
        Ok(Ok(plan)) if plan.mailbox_source_id != token.source => return None,
        Ok(Ok(plan)) => {
            let proxy = plan.route.proxy_now(&plan.login.host, plan.login.port);
            let opened = super::diagnostics::open_session(
                &plan,
                ImapLoginChannel::Backfill,
                shared.events.diagnostics(),
            )
            .await;
            match opened {
                Ok(session) => return Some(HeldSession::new(session, proxy)),
                // Says nothing about this job, which would otherwise stay
                // failed until someone resumes it: the next round tries again.
                Err(ImapError::ServerBusy) => return None,
                Err(error) => failure_code_from_error(error.into()),
            }
        }
        Ok(Err(PlanError::CredentialMissing)) => Some(SyncFailureCode::CredentialMissing),
        Ok(Err(PlanError::CredentialUntrusted)) => Some(SyncFailureCode::CredentialUntrusted),
        Ok(Err(PlanError::Account(error))) => failure_code_from_error(error.into()),
        Err(error) => failure_code_from_error(error),
    };
    if let Some(code) = failed {
        record_failure(shared, token, first, code).await;
    }
    None
}

/// Returns the usable connection, which may have changed after a failed extension probe.
async fn read_imap_history(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    wake: &SyncWake,
    mut connection: HeldSession,
    first: BackfillFolderJob,
) -> (BackfillTurn, Option<HeldSession>) {
    let started = Instant::now();
    let mut did_work = false;
    let mut current = Some(first);
    let mut reconnected = false;
    while let Some(job) = current.take() {
        if wake.has_pending_hot_wake() {
            return (BackfillTurn::Interrupted, Some(connection));
        }
        if did_work && started.elapsed() >= BACKFILL_SLICE_BUDGET {
            return (BackfillTurn::ContinueSoon, Some(connection));
        }
        match backfill_imap_folder(
            shared,
            token,
            wake,
            &mut connection.session,
            &job,
            started,
            &mut did_work,
        )
        .await
        {
            Ok(FolderTurn::Completed) => {}
            Ok(FolderTurn::Stopped) => return (BackfillTurn::Done, Some(connection)),
            Ok(FolderTurn::Interrupted) => return (BackfillTurn::Interrupted, Some(connection)),
            Ok(FolderTurn::ContinueSoon) => return (BackfillTurn::ContinueSoon, Some(connection)),
            Err(SyncError::Imap(ImapError::Protocol(_)))
                if connection.session.identity_disabled && !reconnected =>
            {
                reconnected = true;
                drop(connection);
                let Some(mut fresh) = connect_imap(shared, token, &job).await else {
                    return (BackfillTurn::Done, None);
                };
                fresh.session.identity_disabled = true;
                connection = fresh;
                current = Some(job);
                continue;
            }
            Err(SyncError::Imap(ImapError::Rejected)) => {
                record_failure(shared, token, &job, SyncFailureCode::FolderUnavailable).await;
                return (BackfillTurn::Done, Some(connection));
            }
            Err(error) => {
                if let Some(code) = failure_code_from_error(error) {
                    record_failure(shared, token, &job, code).await;
                }
                return (BackfillTurn::Done, None);
            }
        }
        current = match next_job(shared, token).await {
            Ok(job) => job,
            Err(_) => return (BackfillTurn::Done, None),
        };
    }
    (BackfillTurn::Done, Some(connection))
}

pub(super) async fn backfill_imap_folder(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    wake: &SyncWake,
    session: &mut Session,
    job: &BackfillFolderJob,
    started: Instant,
    did_work: &mut bool,
) -> Result<FolderTurn, SyncError> {
    let target = job_target(job);
    if job.history_covered_since.as_deref() == Some("all") {
        let guard = target.clone();
        with_store(shared, token, move |service| {
            service.complete_backfill_folder(&guard, "all")
        })
        .await?;
        shared.emit_backfill_tasks();
        return Ok(FolderTurn::Completed);
    }

    let since_date = if job.history_target_date == "all" {
        None
    } else {
        Some(parse_date_field(&job.history_target_date)?)
    };
    // Always search up to `window_start + 1 day` (the exact seam with hot sync's
    // `SINCE window_start`) and filter out `cached_ids` in memory below. This fills
    // any intermediate `[history_covered_since .. window_start]` gap left behind if
    // the server previously hid messages older than 30 days (e.g. NetEase 163/126).
    let upper_date = parse_date_field(&job.window_start)?;
    let before_date = upper_date + ChronoDuration::days(1);
    if since_date.is_some_and(|since| since >= before_date) {
        let guard = target.clone();
        let covered = job.window_start.clone();
        with_store(shared, token, move |service| {
            service.complete_backfill_folder(&guard, &covered)
        })
        .await?;
        shared.emit_backfill_tasks();
        return Ok(FolderTurn::Completed);
    }

    let mailbox = session.examine(&job.remote_name).await?;
    if mailbox.uid_validity != job.uid_validity {
        let next_target = SyncTarget {
            uid_validity: mailbox.uid_validity,
            ..target.clone()
        };
        let window_start = job.window_start.clone();
        with_store(shared, token, move |service| {
            service.ensure_generation(&next_target, &window_start)
        })
        .await?;
        shared.emit_backfill_tasks();
        return Ok(FolderTurn::ContinueSoon);
    }

    let remote_uids = session
        .search_history(since_date, before_date, mailbox)
        .await?;
    let guard = target.clone();
    let cached = with_store(shared, token, move |service| service.cached_uids(&guard)).await?;
    let cached_ids: HashSet<u32> = cached.iter().map(|item| item.uid).collect();
    let mut uids: Vec<u32> = remote_uids
        .into_iter()
        .filter(|uid| !cached_ids.contains(uid))
        .collect();
    uids.sort_unstable_by(|a, b| b.cmp(a));
    uids.dedup();

    if uids.is_empty() {
        let guard = target.clone();
        let target_date = job.history_target_date.clone();
        with_store(shared, token, move |service| {
            service.complete_backfill_folder(&guard, &target_date)
        })
        .await?;
        shared.emit_backfill_tasks();
        return Ok(FolderTurn::Completed);
    }

    let estimated_total = job.history_total.unwrap_or_else(|| {
        job.history_fetched
            .saturating_add(u32::try_from(uids.len()).unwrap_or(u32::MAX))
    });
    if job.history_total != Some(estimated_total) {
        let guard = target.clone();
        with_store(shared, token, move |service| {
            service.update_backfill_progress(&guard, 0, Some(estimated_total), None, None)?;
            Ok(())
        })
        .await?;
        shared.emit_backfill_tasks();
    }
    let compatibility = session.compatibility();
    let mut highest_uid = job.highest_uid;
    let mut revision_throttle = RevisionThrottle::new(shared, token, &job.folder_id);

    for batch in uids.chunks(BACKFILL_BATCH_SIZE) {
        if wake.has_pending_hot_wake() {
            return Ok(FolderTurn::Interrupted);
        }
        if *did_work && started.elapsed() >= BACKFILL_SLICE_BUDGET {
            return Ok(FolderTurn::ContinueSoon);
        }
        let Some(active) = next_job(shared, token).await? else {
            return Ok(FolderTurn::Stopped);
        };
        if active.folder_id != job.folder_id {
            return Ok(FolderTurn::ContinueSoon);
        }

        let headers = session.fetch_headers(batch).await?;
        let now = Utc::now();
        let records: Vec<_> = headers
            .iter()
            .map(|header| parse_header(header, now, compatibility))
            .collect();
        highest_uid = highest_uid.max(records.iter().map(|record| record.uid).max().unwrap_or(0));
        let fetched_count = u32::try_from(records.len()).unwrap_or(u32::MAX);
        let guard = target.clone();
        let changed = with_store(shared, token, move |service| {
            let stored = if records.is_empty() {
                0
            } else {
                service
                    .store_message_batch(&guard, &records, highest_uid)?
                    .unwrap_or(0)
            };
            service.update_backfill_progress(
                &guard,
                fetched_count,
                Some(estimated_total),
                None,
                None,
            )?;
            Ok(stored > 0)
        })
        .await?;
        *did_work = true;
        if changed {
            revision_throttle.record();
        }
        shared.emit_backfill_tasks();
    }

    let guard = target.clone();
    let target_date = job.history_target_date.clone();
    with_store(shared, token, move |service| {
        service.complete_backfill_folder(&guard, &target_date)
    })
    .await?;
    revision_throttle.flush();
    shared.emit_backfill_tasks();
    Ok(FolderTurn::Completed)
}

async fn run_ews(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    wake: &SyncWake,
    first: BackfillFolderJob,
) -> BackfillTurn {
    let id = token.account_id.clone();
    let plan = match with_store(shared, token, move |service| Ok(service.ews_plan(&id))).await {
        Ok(Ok(Some(plan))) if plan.mailbox_source_id == token.source => plan,
        Ok(Ok(_)) | Err(SyncError::Stale | SyncError::Closed) => return BackfillTurn::Done,
        Ok(Err(PlanError::CredentialMissing)) => {
            record_failure(shared, token, &first, SyncFailureCode::CredentialMissing).await;
            return BackfillTurn::Done;
        }
        Ok(Err(PlanError::CredentialUntrusted)) => {
            record_failure(shared, token, &first, SyncFailureCode::CredentialUntrusted).await;
            return BackfillTurn::Done;
        }
        Ok(Err(PlanError::Account(error))) => {
            if let Some(code) = failure_code_from_error(error.into()) {
                record_failure(shared, token, &first, code).await;
            }
            return BackfillTurn::Done;
        }
        Err(error) => {
            if let Some(code) = failure_code_from_error(error) {
                record_failure(shared, token, &first, code).await;
            }
            return BackfillTurn::Done;
        }
    };
    let mut client =
        match EwsClient::connect(&plan.route, &plan.endpoint, &plan.user, &plan.password)
            .await
            .map_err(ews::error)
        {
            Ok(client) => client,
            Err(error) => {
                if let Some(code) = failure_code_from_error(error.into()) {
                    record_failure(shared, token, &first, code).await;
                }
                return BackfillTurn::Done;
            }
        };

    let started = Instant::now();
    let mut did_work = false;
    let mut current = Some(first);
    while let Some(job) = current.take() {
        if wake.has_pending_hot_wake() {
            return BackfillTurn::Interrupted;
        }
        if did_work && started.elapsed() >= BACKFILL_SLICE_BUDGET {
            return BackfillTurn::ContinueSoon;
        }
        match backfill_ews_folder(
            shared,
            token,
            wake,
            &mut client,
            &job,
            started,
            &mut did_work,
        )
        .await
        {
            Ok(FolderTurn::Completed) => {}
            Ok(FolderTurn::Stopped) => return BackfillTurn::Done,
            Ok(FolderTurn::Interrupted) => return BackfillTurn::Interrupted,
            Ok(FolderTurn::ContinueSoon) => return BackfillTurn::ContinueSoon,
            Err(SyncError::Imap(ImapError::Rejected)) => {
                record_failure(shared, token, &job, SyncFailureCode::FolderUnavailable).await;
                return BackfillTurn::Done;
            }
            Err(error) => {
                if let Some(code) = failure_code_from_error(error) {
                    record_failure(shared, token, &job, code).await;
                }
                return BackfillTurn::Done;
            }
        }
        current = match next_job(shared, token).await {
            Ok(job) => job,
            Err(_) => return BackfillTurn::Done,
        };
    }
    BackfillTurn::Done
}

pub(super) async fn backfill_ews_folder(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    wake: &SyncWake,
    client: &mut EwsClient,
    job: &BackfillFolderJob,
    started: Instant,
    did_work: &mut bool,
) -> Result<FolderTurn, SyncError> {
    let target = SyncTarget {
        uid_validity: EWS_UID_VALIDITY,
        ..job_target(job)
    };
    if job.history_covered_since.as_deref() == Some("all") {
        let guard = target.clone();
        with_store(shared, token, move |service| {
            service.complete_backfill_folder(&guard, "all")
        })
        .await?;
        shared.emit_backfill_tasks();
        return Ok(FolderTurn::Completed);
    }

    let since = if job.history_target_date == "all" {
        None
    } else {
        Some(date_utc_start(parse_date_field(&job.history_target_date)?)?)
    };
    let mut batch_before = match job.history_cursor_before.as_deref() {
        Some(ts) => DateTime::parse_from_rfc3339(ts)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?,
        None => {
            let upper_str = job
                .history_covered_since
                .as_deref()
                .unwrap_or(&job.window_start);
            let upper = parse_date_field(upper_str)?;
            date_utc_start(upper + ChronoDuration::days(1))?
        }
    };

    let mut offset = 0usize;
    let mut highest_uid = job.highest_uid;
    let mut revision_throttle = RevisionThrottle::new(shared, token, &job.folder_id);

    loop {
        if wake.has_pending_hot_wake() {
            return Ok(FolderTurn::Interrupted);
        }
        if *did_work && started.elapsed() >= BACKFILL_SLICE_BUDGET {
            return Ok(FolderTurn::ContinueSoon);
        }
        let Some(active) = next_job(shared, token).await? else {
            return Ok(FolderTurn::Stopped);
        };
        if active.folder_id != job.folder_id {
            return Ok(FolderTurn::ContinueSoon);
        }

        let page = client
            .items_range(
                &job.remote_name,
                since,
                Some(batch_before),
                offset,
                BACKFILL_BATCH_SIZE,
            )
            .await
            .map_err(ews::error)?;
        if page.scanned == 0 && page.next_offset.is_some() {
            return Err(
                ImapError::Protocol("Exchange returned an empty nonterminal page".into()).into(),
            );
        }

        let oldest_dt = page.items.iter().filter_map(|item| item.received_at).min();
        let guard = target.clone();
        let ids: Vec<String> = page.items.iter().map(|item| item.id.clone()).collect();
        let already_cached = with_store(shared, token, move |service| {
            let id_refs: Vec<_> = ids.iter().map(String::as_str).collect();
            service.ews_cached_items(&guard, &id_refs)
        })
        .await?;

        let mut fetch_items: Vec<EwsItem> = page
            .items
            .iter()
            .filter(|item| !already_cached.contains(&item.id))
            .cloned()
            .collect();
        if !fetch_items.is_empty() {
            client
                .recipients(&mut fetch_items)
                .await
                .map_err(ews::error)?;
        }
        let mut full_by_id: HashMap<String, EwsItem> = fetch_items
            .into_iter()
            .map(|item| (item.id.clone(), item))
            .collect();
        let mut items = page.items;
        for item in &mut items {
            if let Some(full) = full_by_id.remove(&item.id) {
                *item = full;
            }
        }

        let page_total = page
            .total_in_view
            .and_then(|v| u32::try_from(v).ok())
            .map(|view_total| job.history_fetched.saturating_add(view_total));
        let now = Utc::now();
        let finished = page.next_offset.is_none();
        let covered_str = oldest_dt.map(|dt| {
            let date = dt.date_naive().to_string();
            if job.history_target_date != "all" && date < job.history_target_date {
                job.history_target_date.clone()
            } else {
                date
            }
        });
        let strict_older = oldest_dt.filter(|dt| *dt < batch_before);
        let next_cursor_before =
            strict_older.map(|dt| dt.to_rfc3339_opts(SecondsFormat::Millis, true));
        let guard = target.clone();
        let target_date = job.history_target_date.clone();
        let (stored_any, next_highest) = with_store(shared, token, move |service| {
            let existing_uids: HashSet<u32> = service
                .cached_uids(&guard)?
                .into_iter()
                .map(|item| item.uid)
                .collect();
            let assigned = service
                .ews_observed(&guard, items.iter().map(ews::observation))?
                .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
            let records: Vec<_> = items
                .iter()
                .zip(&assigned)
                .filter(|(item, mapped)| {
                    !already_cached.contains(&item.id) && !existing_uids.contains(&mapped.uid)
                })
                .map(|(item, mapped)| ews::message_record(mapped.uid, item, now))
                .collect();
            let max_uid = highest_uid.max(assigned.iter().map(|m| m.uid).max().unwrap_or(0));
            let stored = if records.is_empty() {
                0
            } else {
                service
                    .store_message_batch(&guard, &records, max_uid)?
                    .unwrap_or(0)
            };
            let delta = u32::try_from(records.len()).unwrap_or(u32::MAX);
            service.update_backfill_progress(
                &guard,
                delta,
                page_total,
                covered_str.as_deref(),
                next_cursor_before.as_deref(),
            )?;
            if finished {
                service.complete_backfill_folder(&guard, &target_date)?;
            }
            Ok((
                stored > 0 || assigned.iter().any(|item| item.version_changed),
                max_uid,
            ))
        })
        .await?;

        highest_uid = next_highest;
        *did_work = true;
        if stored_any {
            revision_throttle.record();
        }
        if finished {
            revision_throttle.flush();
        }
        shared.emit_backfill_tasks();

        let Some(next_off) = page.next_offset else {
            return Ok(FolderTurn::Completed);
        };
        if let Some(older) = strict_older {
            batch_before = older;
            offset = 0;
        } else {
            offset = next_off;
        }
    }
}

async fn run_graph(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    wake: &SyncWake,
    first: BackfillFolderJob,
) -> BackfillTurn {
    let id = token.account_id.clone();
    let plan = match with_store(shared, token, move |service| Ok(service.graph_plan(&id))).await {
        Ok(Ok(Some(plan))) if plan.mailbox_source_id == token.source => plan,
        Ok(Ok(_)) | Err(SyncError::Stale | SyncError::Closed) => return BackfillTurn::Done,
        Ok(Err(PlanError::CredentialMissing)) => {
            record_failure(shared, token, &first, SyncFailureCode::CredentialMissing).await;
            return BackfillTurn::Done;
        }
        Ok(Err(PlanError::CredentialUntrusted)) => {
            record_failure(shared, token, &first, SyncFailureCode::CredentialUntrusted).await;
            return BackfillTurn::Done;
        }
        Ok(Err(PlanError::Account(error))) => {
            if let Some(code) = failure_code_from_error(error.into()) {
                record_failure(shared, token, &first, code).await;
            }
            return BackfillTurn::Done;
        }
        Err(error) => {
            if let Some(code) = failure_code_from_error(error) {
                record_failure(shared, token, &first, code).await;
            }
            return BackfillTurn::Done;
        }
    };
    let client = crate::graph::GraphClient::from_plan(&plan);
    let started = Instant::now();
    let mut did_work = false;
    let mut current = Some(first);
    while let Some(job) = current.take() {
        if wake.has_pending_hot_wake() {
            return BackfillTurn::Interrupted;
        }
        if did_work && started.elapsed() >= BACKFILL_SLICE_BUDGET {
            return BackfillTurn::ContinueSoon;
        }
        match backfill_graph_folder(shared, token, wake, &client, &job, started, &mut did_work)
            .await
        {
            Ok(FolderTurn::Completed) => {}
            Ok(FolderTurn::Stopped) => return BackfillTurn::Done,
            Ok(FolderTurn::Interrupted) => return BackfillTurn::Interrupted,
            Ok(FolderTurn::ContinueSoon) => return BackfillTurn::ContinueSoon,
            Err(SyncError::Imap(ImapError::Rejected)) => {
                record_failure(shared, token, &job, SyncFailureCode::FolderUnavailable).await;
                return BackfillTurn::Done;
            }
            Err(error) => {
                if let Some(code) = failure_code_from_error(error) {
                    record_failure(shared, token, &job, code).await;
                }
                return BackfillTurn::Done;
            }
        }
        current = match next_job(shared, token).await {
            Ok(job) => job,
            Err(_) => return BackfillTurn::Done,
        };
    }
    BackfillTurn::Done
}

async fn backfill_graph_folder(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    wake: &SyncWake,
    client: &crate::graph::GraphClient,
    job: &BackfillFolderJob,
    started: Instant,
    did_work: &mut bool,
) -> Result<FolderTurn, SyncError> {
    let target = SyncTarget {
        uid_validity: GRAPH_UID_VALIDITY,
        ..job_target(job)
    };
    if job.history_covered_since.as_deref() == Some("all") {
        let guard = target.clone();
        with_store(shared, token, move |service| {
            service.complete_backfill_folder(&guard, "all")
        })
        .await?;
        shared.emit_backfill_tasks();
        return Ok(FolderTurn::Completed);
    }
    let since = if job.history_target_date == "all" {
        None
    } else {
        Some(date_utc_start(parse_date_field(&job.history_target_date)?)?)
    };
    let batch_before = match job.history_cursor_before.as_deref() {
        Some(ts) => DateTime::parse_from_rfc3339(ts)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?,
        None => {
            let upper_str = job
                .history_covered_since
                .as_deref()
                .unwrap_or(&job.window_start);
            let upper = parse_date_field(upper_str)?;
            date_utc_start(upper + ChronoDuration::days(1))?
        }
    };

    let mut next_link: Option<String> = None;
    let mut highest_uid = job.highest_uid;
    let mut revision_throttle = RevisionThrottle::new(shared, token, &job.folder_id);
    loop {
        if wake.has_pending_hot_wake() {
            return Ok(FolderTurn::Interrupted);
        }
        if *did_work && started.elapsed() >= BACKFILL_SLICE_BUDGET {
            return Ok(FolderTurn::ContinueSoon);
        }
        let Some(active) = next_job(shared, token).await? else {
            return Ok(FolderTurn::Stopped);
        };
        if active.folder_id != job.folder_id {
            return Ok(FolderTurn::ContinueSoon);
        }
        let page = client
            .fetch_history_page(&job.remote_name, next_link.as_deref(), since, batch_before)
            .await
            .map_err(graph::error)?;
        let oldest_dt = page.messages.iter().filter_map(|m| m.received_at).min();
        let finished = page.next_link.is_none();
        let covered_str = oldest_dt.map(|dt| {
            let date = dt.date_naive().to_string();
            if job.history_target_date != "all" && date < job.history_target_date {
                job.history_target_date.clone()
            } else {
                date
            }
        });
        let next_cursor_before = oldest_dt
            .filter(|dt| *dt < batch_before)
            .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Millis, true));
        let now = Utc::now();
        let guard = target.clone();
        let target_date = job.history_target_date.clone();
        let items = page.messages;
        let (stored_any, next_highest) = with_store(shared, token, move |service| {
            let existing_uids: HashSet<u32> = service
                .cached_uids(&guard)?
                .into_iter()
                .map(|item| item.uid)
                .collect();
            let assigned = service
                .graph_observed(&guard, items.iter().map(graph::observation))?
                .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
            let records: Vec<_> = items
                .iter()
                .zip(&assigned)
                .filter(|(_, mapped)| !existing_uids.contains(&mapped.uid))
                .map(|(item, mapped)| graph::message_record(mapped.uid, item, now))
                .collect();
            let max_uid = highest_uid.max(assigned.iter().map(|m| m.uid).max().unwrap_or(0));
            let stored = if records.is_empty() {
                0
            } else {
                service
                    .store_message_batch(&guard, &records, max_uid)?
                    .unwrap_or(0)
            };
            let mut previews = HashMap::new();
            for (item, mapped) in items.iter().zip(&assigned) {
                if !item.body_preview.trim().is_empty()
                    && let Some(id) = service.graph_message_id(&guard, mapped.uid)?
                {
                    previews.insert(id, crate::mail::render::preview(Some(&item.body_preview)));
                }
            }
            if !previews.is_empty() {
                let ids: Vec<_> = previews.keys().cloned().collect();
                let outcomes: Vec<_> = service
                    .preview_targets(&ids)?
                    .into_iter()
                    .map(|identity| {
                        let preview = previews
                            .remove(&identity.message_id)
                            .filter(|v| !v.is_empty());
                        crate::storage::previews::PreviewOutcome {
                            identity,
                            preview,
                            list_unsubscribe: None,
                            list_unsubscribe_post: None,
                        }
                    })
                    .collect();
                let _ = service.preview_commit(&outcomes)?;
            }
            let delta = u32::try_from(records.len()).unwrap_or(u32::MAX);
            service.update_backfill_progress(
                &guard,
                delta,
                None,
                covered_str.as_deref(),
                next_cursor_before.as_deref(),
            )?;
            if finished {
                service.complete_backfill_folder(&guard, &target_date)?;
            }
            Ok((
                stored > 0 || assigned.iter().any(|item| item.version_changed),
                max_uid,
            ))
        })
        .await?;
        highest_uid = next_highest;
        *did_work = true;
        if stored_any {
            revision_throttle.record();
        }
        if finished {
            revision_throttle.flush();
            shared.emit_backfill_tasks();
            return Ok(FolderTurn::Completed);
        }
        shared.emit_backfill_tasks();
        next_link = page.next_link;
    }
}
