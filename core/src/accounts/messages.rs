//! Validated mail read APIs and thin wrappers around synchronization transactions.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, SecondsFormat, Utc};

use super::{AccountService, validate_email_id, validate_uuid};
pub(crate) use crate::storage::messages::{
    BackfillFolderJob, CachedMessage, CodeSource, FolderSyncCursor, NewMailRows, OverviewScope,
    SenderCount, SentRecipient, SyncTarget, TopSender,
};
use crate::{
    AppError,
    mail::{
        ConversationPage, EmailListQuery, EmailPage, EmailSelection, EmailSummary, MAX_KEEP_IDS,
        MAX_SELECTION,
    },
    storage::messages::{PageCursor, ValidatedEmailQuery},
    sync::headers::MessageRecord,
};

/// Fills the local search index for data that predates it, one short
/// transaction per batch with the service lock released in between, so
/// searches and writes interleave. Resumes from the stored progress and stops
/// when the service is dropped.
#[allow(dead_code)]
pub(crate) fn spawn_search_backfill(
    service: &std::sync::Arc<std::sync::Mutex<AccountService>>,
    runtime: &tokio::runtime::Handle,
) -> tokio::task::AbortHandle {
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(25);
    let weak = std::sync::Arc::downgrade(service);
    let task = runtime.spawn(async move {
        loop {
            let Some(service) = weak.upgrade() else {
                return;
            };
            let step = tokio::task::spawn_blocking(move || {
                let mut service = super::lock_service(&service);
                service.search_index_backfill_step()
            })
            .await;
            match step {
                Ok(Ok(false)) => tokio::time::sleep(PAUSE).await,
                // Finished, failed or panicked: the version check retries at
                // the next start, and writers keep the index current anyway.
                _ => return,
            }
        }
    });
    task.abort_handle()
}

/// Re-threads messages stored under older threading rules or after a
/// subject-change policy switch, in short batches with the service lock
/// released in between. Parks on `notify` once caught up and wakes whenever
/// settings or cloud sync change the threading policy.
#[allow(dead_code)]
pub(crate) fn spawn_rethread_backfill(
    service: &std::sync::Arc<std::sync::Mutex<AccountService>>,
    events: crate::events::Events,
    notify: std::sync::Arc<tokio::sync::Notify>,
    runtime: &tokio::runtime::Handle,
) -> tokio::task::AbortHandle {
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(25);
    const STEP_BUDGET: std::time::Duration = std::time::Duration::from_millis(25);
    const MAX_CONSECUTIVE_RETRIES: u32 = 3;
    let weak = std::sync::Arc::downgrade(service);
    let task = runtime.spawn(async move {
        let mut consecutive_failures = 0u32;
        loop {
            let mut rebuild_finished = false;
            loop {
                let Some(service) = weak.upgrade() else {
                    return;
                };
                let step = tokio::task::spawn_blocking(move || {
                    let mut service = super::lock_service(&service);
                    service.rethread_step_with_budget(RETHREAD_BATCH, Some(STEP_BUDGET))
                })
                .await;
                match step {
                    Ok(Ok(outcome)) => {
                        consecutive_failures = 0;
                        rebuild_finished |= outcome.rebuild_finished;
                        if outcome.has_more {
                            tokio::time::sleep(PAUSE).await;
                        } else {
                            break;
                        }
                    }
                    // Transient errors are non-fatal: stop this sweep and retry
                    // with bounded backoff (or wake immediately on notify).
                    _ => {
                        consecutive_failures = consecutive_failures.saturating_add(1);
                        break;
                    }
                }
            }
            if rebuild_finished {
                events.emit(&crate::events::CoreEvent::MailStateChanged(
                    crate::events::MailStateChanged {
                        kind: crate::events::MailStateChangeKind::Flags,
                        source: crate::events::MailChangeSource::User,
                        account_ids: Vec::new(),
                        changed_count: 1,
                        email_ids: Vec::new(),
                        undo_token: None,
                    },
                ));
            }
            if weak.upgrade().is_none() {
                return;
            }
            if consecutive_failures > 0 && consecutive_failures <= MAX_CONSECUTIVE_RETRIES {
                let backoff = std::time::Duration::from_secs(1u64 << (consecutive_failures - 1));
                tokio::select! {
                    _ = notify.notified() => {
                        consecutive_failures = 0;
                    }
                    _ = tokio::time::sleep(backoff) => {}
                }
            } else {
                notify.notified().await;
                consecutive_failures = 0;
            }
        }
    });
    task.abort_handle()
}

/// Re-derives stored inbox categories with the current sender rules, in short
/// batches with the service lock released in between. Errors are non-fatal:
/// the pass resumes from its stored cursor at the next start. Rows that were
/// actually rewritten are announced with a throttled `MailStateChanged` so
/// open lists, the summary rows and badge counts catch up.
#[allow(dead_code)]
pub(crate) fn spawn_category_backfill(
    service: &std::sync::Arc<std::sync::Mutex<AccountService>>,
    runtime: &tokio::runtime::Handle,
    events: &crate::events::Events,
) -> tokio::task::AbortHandle {
    spawn_category_backfill_with(
        service,
        runtime,
        events,
        std::time::Duration::from_millis(25),
        std::time::Duration::from_millis(500),
    )
}

#[allow(dead_code)]
pub(crate) fn spawn_category_backfill_with(
    service: &std::sync::Arc<std::sync::Mutex<AccountService>>,
    runtime: &tokio::runtime::Handle,
    events: &crate::events::Events,
    pause: std::time::Duration,
    announce_every: std::time::Duration,
) -> tokio::task::AbortHandle {
    use crate::events::{CoreEvent, MailChangeSource, MailStateChangeKind, MailStateChanged};

    let weak = std::sync::Arc::downgrade(service);
    let events = std::sync::Arc::clone(events);
    let task = runtime.spawn(async move {
        let mut updated = 0usize;
        let mut account_ids: Vec<String> = Vec::new();
        let mut announced = std::time::Instant::now();
        let flush = |updated: &mut usize,
                     account_ids: &mut Vec<String>,
                     announced: &mut std::time::Instant| {
            if *updated == 0 {
                return;
            }
            events.emit(&CoreEvent::MailStateChanged(MailStateChanged {
                account_ids: std::mem::take(account_ids),
                email_ids: Vec::new(),
                source: MailChangeSource::User,
                kind: MailStateChangeKind::SenderRule,
                changed_count: u32::try_from(*updated).unwrap_or(u32::MAX),
                undo_token: None,
            }));
            *updated = 0;
            *announced = std::time::Instant::now();
        };
        loop {
            let Some(service) = weak.upgrade() else {
                return;
            };
            let step = tokio::task::spawn_blocking(move || {
                let mut service = super::lock_service(&service);
                service.category_backfill_step()
            })
            .await;
            let Ok(Ok(step)) = step else {
                // Failed or panicked: announce rows already committed by
                // earlier batches; the pass resumes from its stored cursor at
                // the next start.
                flush(&mut updated, &mut account_ids, &mut announced);
                return;
            };
            let crate::storage::category_backfill::CategoryBackfillStep {
                finished,
                updated: step_updated,
                rules_rekeyed,
                account_ids: step_accounts,
            } = step;
            updated += step_updated + rules_rekeyed;
            for account_id in step_accounts {
                if !account_ids.contains(&account_id) {
                    account_ids.push(account_id);
                }
            }
            if finished || announced.elapsed() >= announce_every {
                flush(&mut updated, &mut account_ids, &mut announced);
            }
            if finished {
                return;
            }
            tokio::time::sleep(pause).await;
        }
    });
    task.abort_handle()
}

const RETHREAD_BATCH: usize = 64;
const STEP_BUDGET: std::time::Duration = std::time::Duration::from_millis(15);

/// Runs deferred post-startup maintenance and incremental backfills strictly
/// sequentially through a single background task, yielding between short
/// `<= 15 ms` writer-lock slices so interactive mutations and sync never face
/// multi-worker lock stampedes.
///
/// Organization and category repair runs first, followed by the legacy
/// body sweep, threading, move cleanup and search indexing.
pub(crate) fn spawn_background_maintenance(
    service: &std::sync::Arc<std::sync::Mutex<AccountService>>,
    events: crate::events::Events,
    rethread_notify: std::sync::Arc<tokio::sync::Notify>,
    runtime: &tokio::runtime::Handle,
) -> tokio::task::AbortHandle {
    use crate::events::{CoreEvent, MailChangeSource, MailStateChangeKind, MailStateChanged};

    const PAUSE: std::time::Duration = std::time::Duration::from_millis(45);
    const THREAD_REFS_BATCH: usize = 200;
    const SEARCH_BATCH: usize = 300;
    const CATEGORY_ANNOUNCE_EVERY: std::time::Duration = std::time::Duration::from_secs(2);
    const MAX_CONSECUTIVE_RETRIES: u32 = 3;

    let weak = std::sync::Arc::downgrade(service);
    let task = runtime.spawn(async move {
        // Stage 1: organization and category backfill (resumes from cursor across restarts).
        {
            let mut failures = 0u32;
            let mut updated = 0usize;
            let mut account_ids: Vec<String> = Vec::new();
            let mut announced = std::time::Instant::now();
            let flush = |updated: &mut usize,
                         account_ids: &mut Vec<String>,
                         announced: &mut std::time::Instant| {
                if *updated == 0 {
                    return;
                }
                events.emit(&CoreEvent::MailStateChanged(MailStateChanged {
                    account_ids: std::mem::take(account_ids),
                    email_ids: Vec::new(),
                    source: MailChangeSource::User,
                    kind: MailStateChangeKind::SenderRule,
                    changed_count: u32::try_from(*updated).unwrap_or(u32::MAX),
                    undo_token: None,
                }));
                *updated = 0;
                *announced = std::time::Instant::now();
            };
            loop {
                let Some(service) = weak.upgrade() else {
                    return;
                };
                let step = tokio::task::spawn_blocking(move || {
                    let mut service = super::lock_service(&service);
                    service
                        .category_backfill_step()
                        .map_err(|err| (err.code, service.diagnostics.get()))
                })
                .await;
                let step = match step {
                    Ok(Ok(step)) => {
                        failures = 0;
                        step
                    }
                    Ok(Err((code, sink))) => {
                        flush(&mut updated, &mut account_ids, &mut announced);
                        let retrying = code == crate::ErrorCode::StorageUnavailable
                            && failures < MAX_CONSECUTIVE_RETRIES;
                        if let Some(sink) = sink {
                            sink(
                                crate::diagnostics::DiagnosticEvent::CategoryBackfillFailure {
                                    code,
                                    retrying,
                                },
                            );
                        }
                        if !retrying {
                            break;
                        }
                        // Neither the service lock nor a SQLite transaction spans the delay.
                        tokio::time::sleep(PAUSE * (1 << failures)).await;
                        failures += 1;
                        continue;
                    }
                    Err(_) => {
                        flush(&mut updated, &mut account_ids, &mut announced);
                        break;
                    }
                };
                let crate::storage::category_backfill::CategoryBackfillStep {
                    finished,
                    updated: step_updated,
                    rules_rekeyed,
                    account_ids: step_accounts,
                } = step;
                updated += step_updated + rules_rekeyed;
                for account_id in step_accounts {
                    if !account_ids.contains(&account_id) {
                        account_ids.push(account_id);
                    }
                }
                if finished || announced.elapsed() >= CATEGORY_ANNOUNCE_EVERY {
                    flush(&mut updated, &mut account_ids, &mut announced);
                }
                if finished {
                    break;
                }
                tokio::time::sleep(PAUSE).await;
            }
        }

        // Stage 2-5: legacy fetching sweep -> thread-refs backfill -> rethread
        // -> search index backfill, then park on `rethread_notify` until woken.
        let mut consecutive_failures = 0u32;
        loop {
            let mut stage_failed = false;

            // Stage 2: deferred pre-0091 sweep and any unavailable pins. Changed
            // references and transient I/O use the existing bounded backoff.
            if let Some(service) = weak.upgrade() {
                let swept = tokio::task::spawn_blocking(move || {
                    AccountService::sweep_legacy_fetching_bodies(&service)
                })
                .await;
                if !matches!(swept, Ok(Ok(true))) {
                    stage_failed = true;
                }
            } else {
                return;
            }

            // Stage 2.5: zero-network lazy `list_unsubscribe_post` backfill from
            // local MIME blob headers (<= 15 ms per slice outside the DB lock).
            const UNSUB_POST_BATCH: usize = 128;
            loop {
                let Some(service) = weak.upgrade() else {
                    return;
                };
                let step = tokio::task::spawn_blocking(move || {
                    AccountService::unsubscribe_post_backfill_step(
                        &service,
                        UNSUB_POST_BATCH,
                        STEP_BUDGET,
                    )
                })
                .await;
                match step {
                    Ok(Ok(true)) => break,
                    Ok(Ok(false)) => tokio::time::sleep(PAUSE).await,
                    _ => {
                        stage_failed = true;
                        break;
                    }
                }
            }

            // Stage 3: populate `message_thread_refs` before running rethread so
            // threading lookups can use the indexed reference table.
            loop {
                let Some(service) = weak.upgrade() else {
                    return;
                };
                let step = tokio::task::spawn_blocking(move || {
                    let mut service = super::lock_service(&service);
                    service.thread_refs_backfill_step(THREAD_REFS_BATCH, Some(STEP_BUDGET))
                })
                .await;
                match step {
                    Ok(Ok(true)) => break,
                    Ok(Ok(false)) => tokio::time::sleep(PAUSE).await,
                    _ => {
                        stage_failed = true;
                        break;
                    }
                }
            }

            // Stage 4: incremental re-threading.
            let mut rebuild_finished = false;
            loop {
                let Some(service) = weak.upgrade() else {
                    return;
                };
                let step = tokio::task::spawn_blocking(move || {
                    let mut service = super::lock_service(&service);
                    service.rethread_step_with_budget(RETHREAD_BATCH, Some(STEP_BUDGET))
                })
                .await;
                match step {
                    Ok(Ok(outcome)) => {
                        rebuild_finished |= outcome.rebuild_finished;
                        if outcome.has_more {
                            tokio::time::sleep(PAUSE).await;
                        } else {
                            break;
                        }
                    }
                    _ => {
                        stage_failed = true;
                        break;
                    }
                }
            }
            if rebuild_finished {
                events.emit(&CoreEvent::MailStateChanged(MailStateChanged {
                    kind: MailStateChangeKind::Flags,
                    source: MailChangeSource::User,
                    account_ids: Vec::new(),
                    changed_count: 1,
                    email_ids: Vec::new(),
                    undo_token: None,
                }));
            }

            // A tag, reminder or other shared reference may have been the
            // final owner of a now-invalid source. Announce only committed exits.
            let mut cursor = String::new();
            loop {
                let Some(service) = weak.upgrade() else {
                    return;
                };
                let step = tokio::task::spawn_blocking(move || {
                    super::lock_service(&service)
                        .storage_mut()
                        .release_unlinked_moves(&cursor, STEP_BUDGET)
                })
                .await;
                let Ok(Ok((next, changed))) = step else {
                    stage_failed = true;
                    break;
                };
                for account in changed {
                    events.emit(&CoreEvent::Moves(crate::MessagesMoved::refresh(account)));
                }
                let Some(next) = next else { break };
                cursor = next;
                tokio::time::sleep(PAUSE).await;
            }

            // Expire only inactive batches after their notice was consumed.
            let mut after = String::new();
            loop {
                let Some(service) = weak.upgrade() else {
                    return;
                };
                let step = tokio::task::spawn_blocking(move || {
                    super::lock_service(&service)
                        .storage_mut()
                        .trim_move_history(&after)
                })
                .await;
                match step {
                    Ok(Ok(Some(next))) => {
                        after = next;
                        tokio::time::sleep(PAUSE).await;
                    }
                    Ok(Ok(None)) => break,
                    _ => {
                        stage_failed = true;
                        break;
                    }
                }
            }

            // Stage 5: local FTS5 search index backfill (time-budgeted).
            loop {
                let Some(service) = weak.upgrade() else {
                    return;
                };
                let step = tokio::task::spawn_blocking(move || {
                    let mut service = super::lock_service(&service);
                    service.search_index_backfill_step_with_budget(SEARCH_BATCH, Some(STEP_BUDGET))
                })
                .await;
                match step {
                    Ok(Ok(true)) => break,
                    Ok(Ok(false)) => tokio::time::sleep(PAUSE).await,
                    _ => {
                        stage_failed = true;
                        break;
                    }
                }
            }

            if weak.upgrade().is_none() {
                return;
            }
            if stage_failed {
                consecutive_failures = consecutive_failures.saturating_add(1);
            } else {
                consecutive_failures = 0;
            }
            if consecutive_failures > 0 && consecutive_failures <= MAX_CONSECUTIVE_RETRIES {
                let backoff = std::time::Duration::from_secs(1u64 << (consecutive_failures - 1));
                tokio::select! {
                    _ = rethread_notify.notified() => {
                        consecutive_failures = 0;
                    }
                    _ = tokio::time::sleep(backoff) => {}
                }
            } else {
                rethread_notify.notified().await;
                consecutive_failures = 0;
            }
        }
    });
    task.abort_handle()
}

impl AccountService {
    pub(crate) fn sweep_legacy_fetching_bodies(
        service: &std::sync::Mutex<Self>,
    ) -> Result<bool, AppError> {
        let sweep = super::lock_service(service)
            .storage
            .prepare_legacy_body_sweep()?;
        let Some(sweep) = sweep else {
            return Ok(true);
        };
        let verified = sweep.verify()?;
        super::lock_service(service)
            .storage
            .finish_legacy_body_sweep(verified)
    }

    /// Advances zero-network local blob header scanning for `list_unsubscribe_post`.
    /// Returns `Ok(true)` once the PK-cursor sweep is complete.
    pub(crate) fn unsubscribe_post_backfill_step(
        service: &std::sync::Mutex<Self>,
        batch: usize,
        budget: std::time::Duration,
    ) -> Result<bool, AppError> {
        let Some(prepared) = super::lock_service(service)
            .storage
            .prepare_unsubscribe_post_backfill(batch)?
        else {
            return Ok(true);
        };
        let (resolved, cursor_id, finished) = prepared.scan(budget);
        super::lock_service(service)
            .storage
            .commit_unsubscribe_post_backfill(&resolved, &cursor_id, finished)?;
        Ok(finished)
    }

    pub(crate) fn thread_refs_backfill_step(
        &mut self,
        limit: usize,
        budget: Option<std::time::Duration>,
    ) -> Result<bool, AppError> {
        self.storage.thread_refs_backfill_step(limit, budget)
    }
    #[cfg(test)]
    pub(crate) fn rethread_step(&mut self, limit: usize) -> Result<usize, AppError> {
        self.storage.rethread_step(limit)
    }

    #[cfg(test)]
    pub(crate) fn rethread_step_detailed(
        &mut self,
        limit: usize,
    ) -> Result<crate::storage::conversations::RethreadStepOutcome, AppError> {
        self.storage.rethread_step_detailed(limit)
    }

    pub(crate) fn rethread_step_with_budget(
        &mut self,
        limit: usize,
        budget: Option<std::time::Duration>,
    ) -> Result<crate::storage::conversations::RethreadStepOutcome, AppError> {
        self.storage.rethread_step_with_budget(limit, budget)
    }

    pub(crate) fn set_subject_change_threading(
        &mut self,
        policy: crate::settings::SubjectChangeThreading,
    ) -> Result<bool, AppError> {
        self.storage.set_subject_change_threading(policy)
    }

    pub(crate) fn category_backfill_step(
        &mut self,
    ) -> Result<crate::storage::category_backfill::CategoryBackfillStep, AppError> {
        if let Some(step) = self.storage.repair_organization(STEP_BUDGET)? {
            return Ok(step);
        }
        self.storage
            .category_backfill_step(crate::storage::category_backfill::BATCH)
    }

    pub(crate) fn search_index_backfill_step(&mut self) -> Result<bool, AppError> {
        self.storage
            .search_index_backfill_step(crate::storage::search_index::BACKFILL_BATCH)
    }

    pub(crate) fn search_index_backfill_step_with_budget(
        &mut self,
        batch: usize,
        budget: Option<std::time::Duration>,
    ) -> Result<bool, AppError> {
        self.storage
            .search_index_backfill_step_with_budget(batch, budget)
    }

    pub fn list_emails(&self, query: &EmailListQuery) -> Result<EmailPage, AppError> {
        self.storage.list_emails(&validate_query(query)?)
    }

    /// Inbox mail received after `since` (RFC 3339, already normalized):
    /// per-account counts and the newest `latest` messages.
    pub(crate) fn overview_new_mail(
        &self,
        scope: &OverviewScope<'_>,
        since: &str,
        latest: u32,
    ) -> Result<NewMailRows, AppError> {
        self.storage.overview_new_mail(scope, since, latest)
    }

    /// The top senders of inbox mail received after `since`.
    pub(crate) fn overview_new_senders(
        &self,
        scope: &OverviewScope<'_>,
        since: &str,
        limit: u32,
    ) -> Result<Vec<TopSender>, AppError> {
        self.storage.overview_new_senders(scope, since, limit)
    }

    /// The top senders with at least `min_count` unread inbox messages.
    pub(crate) fn overview_unread_senders(
        &self,
        scope: &OverviewScope<'_>,
        min_count: u32,
        limit: u32,
    ) -> Result<Vec<TopSender>, AppError> {
        self.storage
            .overview_unread_senders(scope, min_count, limit)
    }

    pub(crate) fn overview_starred_unread(
        &self,
        scope: &OverviewScope<'_>,
    ) -> Result<u32, AppError> {
        self.storage.overview_starred_unread(scope)
    }

    pub(crate) fn overview_priority_unread(
        &self,
        scope: &OverviewScope<'_>,
    ) -> Result<u32, AppError> {
        self.storage.overview_priority_unread(scope)
    }

    pub(crate) fn overview_focused_unread(
        &self,
        scope: &OverviewScope<'_>,
        code_cutoff: &str,
        limit: u32,
    ) -> Result<Vec<EmailSummary>, AppError> {
        self.storage
            .overview_focused_unread(scope, code_cutoff, limit)
    }

    pub(crate) fn overview_category_unread(
        &self,
        scope: &OverviewScope<'_>,
        code_cutoff: &str,
    ) -> Result<
        (
            crate::mail::CategoryUnreadCounts,
            Vec<crate::mail::CategoryUnreadItem>,
        ),
        AppError,
    > {
        self.storage.overview_category_unread(scope, code_cutoff)
    }

    pub(crate) fn overview_code_sources(
        &self,
        scope: &OverviewScope<'_>,
        after: &str,
        limit: u32,
        max_text_bytes: usize,
    ) -> Result<Vec<CodeSource>, AppError> {
        self.storage
            .overview_code_sources(scope, after, limit, max_text_bytes)
    }

    pub(crate) fn overview_attachments(
        &self,
        scope: &OverviewScope<'_>,
        after: &str,
        limit: u32,
    ) -> Result<Vec<(EmailSummary, Vec<crate::mail::AttachmentSummary>)>, AppError> {
        self.storage.overview_attachments(scope, after, limit)
    }

    /// Inbox mail received per range `[bounds[i], bounds[i + 1])`, archived
    /// mail included.
    pub(crate) fn overview_received(
        &self,
        scope: &OverviewScope<'_>,
        bounds: &[String],
    ) -> Result<Vec<u32>, AppError> {
        self.storage.overview_received(scope, bounds)
    }

    pub(crate) fn overview_inbox_unread(
        &self,
        scope: &OverviewScope<'_>,
        from: &str,
        to: &str,
    ) -> Result<(u32, u32), AppError> {
        self.storage.overview_inbox_unread(scope, from, to)
    }

    pub(crate) fn overview_sent(
        &self,
        scope: &OverviewScope<'_>,
        from: &str,
        to: &str,
    ) -> Result<u32, AppError> {
        self.storage.overview_sent(scope, from, to)
    }

    pub(crate) fn overview_history_complete(
        &self,
        scope: &OverviewScope<'_>,
        window_start_by: &str,
    ) -> Result<bool, AppError> {
        self.storage
            .overview_history_complete(scope, window_start_by)
    }

    pub(crate) fn overview_senders(
        &self,
        scope: &OverviewScope<'_>,
        from: &str,
        to: &str,
    ) -> Result<Vec<SenderCount>, AppError> {
        self.storage.overview_senders(scope, from, to)
    }

    pub(crate) fn overview_sender_name(
        &self,
        scope: &OverviewScope<'_>,
        address: &str,
        from: &str,
        to: &str,
    ) -> Result<Option<(String, String)>, AppError> {
        self.storage.overview_sender_name(scope, address, from, to)
    }

    pub(crate) fn overview_sent_recipients(
        &self,
        scope: &OverviewScope<'_>,
        from: &str,
        to: &str,
    ) -> Result<Vec<SentRecipient>, AppError> {
        self.storage.overview_sent_recipients(scope, from, to)
    }

    pub(crate) fn overview_sent_to(
        &self,
        scope: &OverviewScope<'_>,
        candidates: &[String],
    ) -> Result<Vec<String>, AppError> {
        self.storage.overview_sent_to(scope, candidates)
    }

    pub(crate) fn known_correspondents(
        &self,
        account_id: &str,
        candidates: &[String],
    ) -> Result<Vec<String>, AppError> {
        self.storage.known_correspondents(account_id, candidates)
    }

    pub(crate) fn overview_own_addresses(&self) -> Result<Vec<String>, AppError> {
        self.storage.overview_own_addresses()
    }

    pub(crate) fn overview_snoozes(
        &self,
        scope: &OverviewScope<'_>,
        today_end: &str,
        limit: u32,
    ) -> Result<crate::storage::messages::SnoozeOverviewRows, AppError> {
        self.storage.overview_snoozes(scope, today_end, limit)
    }

    pub(crate) fn overview_action_items(
        &self,
        scope: &OverviewScope<'_>,
        since_14d: &str,
        today_start_dt: chrono::DateTime<chrono::Utc>,
        today_end_dt: chrono::DateTime<chrono::Utc>,
        upcoming_end_dt: chrono::DateTime<chrono::Utc>,
        limit: usize,
    ) -> Result<Vec<(EmailSummary, crate::mail::action_items::DetectedActionItem)>, AppError> {
        self.storage.overview_action_items(
            scope,
            since_14d,
            today_start_dt,
            today_end_dt,
            upcoming_end_dt,
            limit,
        )
    }

    pub(crate) fn overview_awaiting_replies(
        &self,
        scope: &OverviewScope<'_>,
        since_14d: &str,
        limit: u32,
    ) -> Result<Vec<(EmailSummary, Option<String>)>, AppError> {
        self.storage
            .overview_awaiting_replies(scope, since_14d, limit)
    }

    /// The first [`MAX_SELECTION`] messages `list_emails` would show for the
    /// query, in the same order; its `limit` and `cursor` are ignored.
    pub fn select_emails(&self, query: &EmailListQuery) -> Result<EmailSelection, AppError> {
        self.select_emails_up_to(query, MAX_SELECTION)
    }

    pub(crate) fn select_emails_up_to(
        &self,
        query: &EmailListQuery,
        limit: u32,
    ) -> Result<EmailSelection, AppError> {
        let query = EmailListQuery {
            limit: None,
            cursor: None,
            ..query.clone()
        };
        let validated = validate_query(&query)?;
        self.storage.select_emails(&validated.query, limit)
    }

    pub(crate) fn email_summary(&self, email_id: &str) -> Result<EmailSummary, AppError> {
        validate_email_id(email_id)?;
        self.storage.email_summary(email_id)
    }

    pub fn mail_conversation(&self, email_id: &str) -> Result<ConversationPage, AppError> {
        validate_email_id(email_id)?;
        self.storage.mail_conversation(email_id)
    }

    pub(crate) fn conversation_page(
        &self,
        email_id: &str,
        after: Option<(&str, &str)>,
        limit: u32,
    ) -> Result<ConversationPage, AppError> {
        validate_email_id(email_id)?;
        self.storage.conversation_page(email_id, after, limit)
    }

    pub(crate) fn conversation_page_snapshot(
        &self,
        email_id: &str,
        after: Option<(&str, &str)>,
        limit: u32,
    ) -> Result<Option<ConversationPage>, AppError> {
        validate_email_id(email_id)?;
        self.storage
            .conversation_page_snapshot(email_id, after, limit)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn sync_folders(
        &self,
        account_id: &str,
        source: &str,
    ) -> Result<Vec<(String, String)>, AppError> {
        self.storage.sync_folders(account_id, source)
    }

    pub(crate) fn sync_folders_with_requested(
        &self,
        account_id: &str,
        source: &str,
        requested_ids: &std::collections::HashSet<String>,
    ) -> Result<Vec<(String, String)>, AppError> {
        self.storage
            .sync_folders_with_requested(account_id, source, requested_ids)
    }

    pub(crate) fn selectable_remote_folder_account(
        &self,
        folder_id: &str,
    ) -> Result<Option<String>, AppError> {
        self.storage.selectable_remote_folder_account(folder_id)
    }

    pub(crate) fn inbox_folder_ids(
        &self,
        account_id: &str,
        source: &str,
    ) -> Result<std::collections::HashSet<String>, AppError> {
        self.storage.inbox_folder_ids(account_id, source)
    }

    pub(crate) fn on_demand_mirror_folder_account(
        &self,
        folder_id: &str,
    ) -> Result<Option<String>, AppError> {
        self.storage.on_demand_mirror_folder_account(folder_id)
    }

    pub(crate) fn on_demand_mirror_folder_ids(
        &self,
        account_id: &str,
        source: &str,
    ) -> Result<std::collections::HashSet<String>, AppError> {
        self.storage.on_demand_mirror_folder_ids(account_id, source)
    }

    pub(crate) fn folder_role(
        &self,
        account_id: &str,
        source: &str,
        folder_id: &str,
    ) -> Result<Option<crate::mail::FolderRole>, AppError> {
        self.storage.folder_role(account_id, source, folder_id)
    }

    pub(crate) fn folder_has_pending_unread_changes(
        &self,
        account_id: &str,
        folder_id: &str,
    ) -> Result<bool, AppError> {
        self.storage
            .folder_has_pending_unread_changes(account_id, folder_id)
    }

    pub(crate) fn synced_folder_total_count(
        &self,
        folder_id: &str,
    ) -> Result<Option<u32>, AppError> {
        self.storage.synced_folder_total_count(folder_id)
    }

    pub(crate) fn update_folder_counts(
        &mut self,
        account_id: &str,
        source: &str,
        folder_id: &str,
        unread: u32,
        total: u32,
    ) -> Result<Option<usize>, AppError> {
        self.storage
            .update_folder_counts(account_id, source, folder_id, unread, total)
    }

    pub(crate) fn ensure_generation(
        &mut self,
        target: &SyncTarget,
        window_start: &str,
    ) -> Result<Option<FolderSyncCursor>, AppError> {
        self.storage.ensure_generation(target, window_start)
    }

    pub(crate) fn cached_uids(&self, target: &SyncTarget) -> Result<Vec<CachedMessage>, AppError> {
        self.storage.cached_uids(target)
    }

    pub(crate) fn sent_identity_refresh_uids(
        &self,
        account: &str,
        source: &str,
        folder: &str,
        policy: &str,
    ) -> Result<Vec<u32>, AppError> {
        self.storage
            .sent_identity_refresh_uids(account, source, folder, policy)
    }

    pub(crate) fn reconcile_sent_folder(
        &mut self,
        account: &str,
        source: &str,
        folder: &str,
    ) -> Result<Option<usize>, AppError> {
        self.storage.reconcile_sent_folder(account, source, folder)
    }

    pub(crate) fn store_sent_identity_batch(
        &mut self,
        target: &SyncTarget,
        records: &[MessageRecord],
        requested: &[u32],
        policy: &str,
    ) -> Result<Option<usize>, AppError> {
        self.storage
            .store_sent_identity_batch(target, records, requested, policy)
    }

    pub(crate) fn store_message_batch(
        &mut self,
        target: &SyncTarget,
        records: &[MessageRecord],
        highest_uid: u32,
    ) -> Result<Option<usize>, AppError> {
        self.storage
            .store_message_batch(target, records, highest_uid)
    }

    pub(crate) fn new_arrivals(
        &self,
        target: &SyncTarget,
        uids: &[u32],
        since: &str,
    ) -> Result<Vec<crate::events::NewMailMessage>, AppError> {
        self.storage.new_arrivals(target, uids, since)
    }

    pub(crate) fn begin_backfill(
        &mut self,
        target: &SyncTarget,
        capped: bool,
    ) -> Result<Option<usize>, AppError> {
        self.storage.begin_backfill(target, capped)
    }

    pub(crate) fn finish_backfill(
        &mut self,
        target: &SyncTarget,
        capped: bool,
    ) -> Result<Option<usize>, AppError> {
        self.storage.finish_backfill(target, capped)
    }

    pub(crate) fn mark_deleted(
        &mut self,
        target: &SyncTarget,
        uids: &[u32],
    ) -> Result<Option<usize>, AppError> {
        self.storage.mark_deleted(target, uids)
    }

    pub(crate) fn apply_flags(
        &mut self,
        target: &SyncTarget,
        flags: &[(u32, Vec<String>)],
    ) -> Result<Option<usize>, AppError> {
        self.storage.apply_flags(target, flags)
    }

    pub(crate) fn schedule_account_backfill(
        &mut self,
        account_id: &str,
        window: crate::settings::SyncWindow,
        today: chrono::NaiveDate,
    ) -> Result<bool, AppError> {
        validate_uuid(account_id, "accountId")?;
        self.storage
            .schedule_account_backfill(account_id, window, today)
    }

    pub(crate) fn reopen_folder_backfill_for_unhidden_history(
        &mut self,
        target: &SyncTarget,
        window: crate::settings::SyncWindow,
        today: chrono::NaiveDate,
    ) -> Result<crate::storage::messages::ReopenHistoryOutcome, AppError> {
        self.storage
            .reopen_folder_backfill_for_unhidden_history(target, window, today)
    }

    pub(crate) fn load_older_folder(
        &mut self,
        folder_id: &str,
        days: i64,
    ) -> Result<(String, bool), AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.load_older_folder(folder_id, days)
    }

    pub(crate) fn control_account_backfill(
        &mut self,
        account_id: &str,
        action: crate::sync::backfill::BackfillControlAction,
    ) -> Result<bool, AppError> {
        validate_uuid(account_id, "accountId")?;
        self.storage.control_account_backfill(account_id, action)
    }

    pub(crate) fn next_backfill_folder(
        &self,
        account_id: &str,
        source: &str,
    ) -> Result<Option<BackfillFolderJob>, AppError> {
        self.storage.next_backfill_folder(account_id, source)
    }

    pub(crate) fn update_backfill_progress(
        &mut self,
        target: &SyncTarget,
        fetched_delta: u32,
        total: Option<u32>,
        covered_since: Option<&str>,
        cursor_before: Option<&str>,
    ) -> Result<Option<usize>, AppError> {
        self.storage.update_backfill_progress(
            target,
            fetched_delta,
            total,
            covered_since,
            cursor_before,
        )
    }

    pub(crate) fn complete_backfill_folder(
        &mut self,
        target: &SyncTarget,
        covered_since: &str,
    ) -> Result<Option<usize>, AppError> {
        self.storage.complete_backfill_folder(target, covered_since)
    }

    pub(crate) fn fail_backfill_folder(
        &mut self,
        target: &SyncTarget,
        code: crate::sync::manager::SyncFailureCode,
    ) -> Result<Option<usize>, AppError> {
        self.storage.fail_backfill_folder(target, code)
    }

    pub(crate) fn backfill_tasks(
        &self,
    ) -> Result<Vec<crate::sync::backfill::AccountBackfillTask>, AppError> {
        self.storage.backfill_tasks()
    }
}

pub(crate) fn normalized_time(value: &str, field: &str) -> Result<String, AppError> {
    let time = DateTime::parse_from_rfc3339(value)
        .map_err(|_| AppError::validation(field))?
        .with_timezone(&Utc);
    // The persistent representation has four-digit years, so its lexical order
    // matches chronological order for every accepted query and cursor value.
    let formatted = time.to_rfc3339_opts(SecondsFormat::Millis, true);
    if formatted.len() != 24 {
        return Err(AppError::validation(field));
    }
    Ok(formatted)
}

fn validate_query(query: &EmailListQuery) -> Result<ValidatedEmailQuery, AppError> {
    let mut query = query.clone();
    // Always clear internal resolved server-archive targets so callers cannot
    // inject arbitrary folder IDs bypassing `bind_server_archive_query`.
    query.resolved_server_archive_folder_ids = None;
    query.resolved_all_mail_archive_folder_ids.clear();
    if let Some(accounts) = &query.account_ids {
        for account in accounts {
            validate_uuid(account, "accountIds")?;
        }
    }
    if query.folder_id.is_some() && query.folder_role.is_some() {
        return Err(AppError::validation("folderId"));
    }
    if query.server_archive == Some(true)
        && (query.folder_id.is_some() || query.folder_role.is_some())
    {
        return Err(AppError::validation("serverArchive"));
    }
    if let Some(folder_id) = &query.folder_id {
        validate_uuid(folder_id, "folderId")?;
    }
    if let Some(tag_id) = &query.tag_id {
        validate_uuid(tag_id, "tagId")?;
    }
    if query.tag_ids.len() > 20 {
        return Err(AppError::validation("tagIds"));
    }
    for tag_id in &query.tag_ids {
        validate_uuid(tag_id, "tagIds")?;
    }
    if query.keep_ids.len() > MAX_KEEP_IDS {
        return Err(AppError::validation("keepIds"));
    }
    for id in &query.keep_ids {
        validate_email_id(id).map_err(|_| AppError::validation("keepIds"))?;
    }
    let limit = query.limit.unwrap_or(50);
    if !(1..=200).contains(&limit) {
        return Err(AppError::validation("limit"));
    }
    query.received_after = query
        .received_after
        .as_deref()
        .map(|value| normalized_time(value, "receivedAfter"))
        .transpose()?;
    query.received_before = query
        .received_before
        .as_deref()
        .map(|value| normalized_time(value, "receivedBefore"))
        .transpose()?;
    for (slot, field) in [
        (&mut query.text, "text"),
        (&mut query.from_query, "fromQuery"),
        (&mut query.to_query, "toQuery"),
        (&mut query.subject_query, "subjectQuery"),
        (&mut query.body_query, "bodyQuery"),
        (&mut query.attachment_query, "attachmentQuery"),
    ] {
        *slot = slot
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        if let Some(value) = slot.as_deref() {
            crate::storage::search_index::parse_field_query(value, field)?;
        }
    }
    let _ = crate::storage::search_index::SearchPlan::from_query(&query)?;
    query.from_address = query
        .from_address
        .as_deref()
        .map(|value| super::contacts::normalize_sender_address(value, "fromAddress"))
        .transpose()?;
    query.from_sender_name = super::contacts::normalize_optional_sender_name(
        query.from_sender_name.as_deref(),
        "fromSenderName",
    )?
    .map(|(_, key)| key);
    if let Some(subject) = &mut query.exact_subject {
        let trimmed = subject.trim_matches(' ');
        if query.from_address.is_none()
            || trimmed.trim().is_empty()
            || trimmed.chars().count() > 998
            || trimmed.chars().any(char::is_control)
        {
            return Err(AppError::validation("exactSubject"));
        }
        *subject = trimmed.to_owned();
    }
    if query.from_sender_name.is_some() && query.from_address.is_none() {
        return Err(AppError::validation("fromSenderName"));
    }
    if !query.correspondent_addresses.is_empty() {
        if query.from_address.is_some() || query.from_sender_name.is_some() {
            return Err(AppError::validation("correspondentAddresses"));
        }
        if query.correspondent_addresses.len() > crate::contacts::MAX_CORRESPONDENT_ADDRESSES {
            return Err(AppError::validation("correspondentAddresses"));
        }
        let mut normalized = Vec::with_capacity(query.correspondent_addresses.len());
        for value in &query.correspondent_addresses {
            let addr = super::contacts::normalize_sender_address(value, "correspondentAddresses")?;
            if !normalized.contains(&addr) {
                normalized.push(addr);
            }
        }
        query.correspondent_addresses = normalized;
    }
    let cursor = query
        .cursor
        .as_ref()
        .map(|value| {
            // Cursor shape is tiny; reject oversized untrusted values before allocating decoded data.
            if value.len() > 1024 {
                return Err(AppError::validation("cursor"));
            }
            let bytes = URL_SAFE_NO_PAD
                .decode(value)
                .map_err(|_| AppError::validation("cursor"))?;
            let mut cursor: PageCursor =
                serde_json::from_slice(&bytes).map_err(|_| AppError::validation("cursor"))?;
            validate_email_id(&cursor.i).map_err(|_| AppError::validation("cursor"))?;
            cursor.r = normalized_time(&cursor.r, "cursor")?;
            Ok(cursor)
        })
        .transpose()?;
    Ok(ValidatedEmailQuery {
        query,
        cursor,
        limit,
    })
}

impl AccountService {
    #[cfg(test)]
    pub(crate) fn set_message_flag(
        &mut self,
        message_id: &str,
        flag: crate::storage::Flag,
        wanted: bool,
    ) -> Result<crate::storage::LocalChange, AppError> {
        validate_email_id(message_id)?;
        // A local Sent copy has no server message to flag (sending.md section 9.4).
        if message_id.starts_with(crate::mail::LOCAL_SENT_PREFIX) {
            return Err(AppError::validation("emailId"));
        }
        self.storage.set_message_flag(message_id, flag, wanted)
    }

    pub(crate) fn set_messages_flags(
        &mut self,
        message_ids: &[String],
        is_read: Option<bool>,
        is_starred: Option<bool>,
    ) -> Result<crate::storage::BatchFlagOutcome, AppError> {
        self.storage
            .set_messages_flags(message_ids, is_read, is_starred)
    }

    pub fn list_mail_tags(&self) -> Result<Vec<crate::mail::MailTag>, AppError> {
        self.storage.list_mail_tags()
    }

    pub(crate) fn list_mail_tags_for_accounts(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<crate::mail::MailTag>, AppError> {
        self.storage.list_mail_tags_for_accounts(account_ids)
    }

    pub(crate) fn find_mail_tag_by_id_or_name(
        &self,
        identifier: &str,
    ) -> Result<Option<crate::mail::MailTag>, AppError> {
        self.storage.find_mail_tag_by_id_or_name(identifier)
    }

    pub(crate) fn next_tag_preset_color(&self) -> Result<String, AppError> {
        self.storage.next_tag_preset_color()
    }

    pub fn create_mail_tag(
        &mut self,
        request: &crate::mail::CreateMailTagRequest,
    ) -> Result<crate::mail::MailTag, AppError> {
        self.storage.create_mail_tag(request)
    }

    pub fn update_mail_tag(
        &mut self,
        request: &crate::mail::UpdateMailTagRequest,
    ) -> Result<crate::mail::MailTag, AppError> {
        self.storage.update_mail_tag(request)
    }

    pub fn delete_mail_tag(&mut self, id: &str) -> Result<(), AppError> {
        self.storage.delete_mail_tag(id)
    }

    pub fn reorder_mail_tags(
        &mut self,
        tag_ids: &[String],
    ) -> Result<Vec<crate::mail::MailTag>, AppError> {
        self.storage.reorder_mail_tags(tag_ids)
    }

    pub fn list_mail_categories(
        &self,
        request: &crate::mail::ListMailCategoriesRequest,
    ) -> Result<Vec<crate::mail::MailCategoryDef>, AppError> {
        self.storage.list_mail_categories(request)
    }

    pub(crate) fn find_mail_category_by_id_or_name(
        &self,
        identifier: &str,
    ) -> Result<Option<crate::mail::MailCategoryDef>, AppError> {
        self.storage.find_mail_category_by_id_or_name(identifier)
    }

    pub fn create_mail_category(
        &mut self,
        request: &crate::mail::CreateMailCategoryRequest,
    ) -> Result<crate::mail::MailCategoryDef, AppError> {
        self.storage.create_mail_category(request)
    }

    pub fn update_mail_category(
        &mut self,
        request: &crate::mail::UpdateMailCategoryRequest,
    ) -> Result<crate::mail::MailCategoryDef, AppError> {
        self.storage.update_mail_category(request)
    }

    pub fn delete_mail_category(&mut self, id: &str) -> Result<(), AppError> {
        self.storage.delete_mail_category(id)
    }

    pub fn reorder_mail_categories(
        &mut self,
        category_ids: &[crate::mail::MailCategory],
    ) -> Result<Vec<crate::mail::MailCategoryDef>, AppError> {
        self.storage.reorder_mail_categories(category_ids)
    }

    pub(crate) fn set_emails_category(
        &mut self,
        request: &crate::mail::SetEmailsCategoryRequest,
    ) -> Result<
        (
            crate::mail::SetEmailsCategoryOutcome,
            crate::storage::archives::ArchiveEffects,
        ),
        AppError,
    > {
        self.storage.set_emails_category(request)
    }

    pub(crate) fn restore_emails_category(
        &mut self,
        request: &crate::mail::RestoreEmailsCategoryRequest,
    ) -> Result<crate::storage::archives::ArchiveEffects, AppError> {
        self.storage.restore_emails_category(request)
    }

    pub fn list_mail_rules(&self) -> Result<Vec<crate::mail::MailRule>, AppError> {
        self.storage.list_mail_rules()
    }

    pub(crate) fn account_backends(
        &self,
    ) -> Result<std::collections::HashMap<String, crate::accounts::backend::MailBackend>, AppError>
    {
        Ok(self
            .storage
            .account_backend_map()?
            .into_iter()
            .map(|(id, profile)| (id, profile.backend))
            .collect())
    }

    pub(crate) fn validate_mail_rule_draft(
        &self,
        request: &crate::mail::UpsertMailRuleRequest,
        has_pending_new_tags: bool,
    ) -> Result<(), AppError> {
        self.storage
            .validate_mail_rule_draft(request, has_pending_new_tags)
    }

    pub fn upsert_mail_rule(
        &mut self,
        request: &crate::mail::UpsertMailRuleRequest,
    ) -> Result<crate::mail::MailRule, AppError> {
        self.storage.upsert_mail_rule(request)
    }

    pub(crate) fn upsert_mail_rule_with_new_tags(
        &mut self,
        request: &crate::mail::UpsertMailRuleRequest,
        new_tag_names: &[String],
    ) -> Result<(crate::mail::MailRule, Vec<crate::mail::MailTag>), AppError> {
        self.storage
            .upsert_mail_rule_with_new_tags(request, new_tag_names)
    }

    pub fn delete_mail_rule(&mut self, rule_id: &str) -> Result<bool, AppError> {
        self.storage.delete_mail_rule(rule_id)
    }

    pub fn reorder_mail_rules(
        &mut self,
        rule_ids: &[String],
    ) -> Result<Vec<crate::mail::MailRule>, AppError> {
        self.storage.reorder_mail_rules(rule_ids)
    }

    pub fn preview_mail_rule(
        &self,
        request: &crate::mail::RunMailRuleRequest,
    ) -> Result<crate::mail::MailRulePreview, AppError> {
        self.storage.preview_mail_rule(request)
    }

    pub fn preview_mail_rule_scoped(
        &self,
        request: &crate::mail::RunMailRuleRequest,
        allowed_accounts: Option<&[String]>,
    ) -> Result<crate::mail::MailRulePreview, AppError> {
        self.storage
            .preview_mail_rule_scoped(request, allowed_accounts)
    }

    pub(crate) fn run_mail_rule_scoped(
        &mut self,
        request: &crate::mail::RunMailRuleRequest,
        allowed_accounts: Option<&[String]>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<
        (
            crate::mail::MailRuleRunOutcome,
            crate::storage::rules::IncomingRuleEffects,
        ),
        AppError,
    > {
        let policy = self.archive_policy();
        self.storage
            .run_mail_rule_scoped_with_policy(request, allowed_accounts, now, &policy)
    }

    pub(crate) fn apply_incoming_rules_to_uids(
        &mut self,
        target: &crate::storage::messages::SyncTarget,
        uids: &[u32],
        now: chrono::DateTime<chrono::Utc>,
    ) -> crate::storage::rules::IncomingRuleEffects {
        let policy = self.archive_policy();
        match self
            .storage
            .apply_incoming_rules_to_uids_with_policy(target, uids, now, &policy)
        {
            Ok(effects) => effects,
            Err(err) => {
                if let Some(sink) = self.storage.diagnostics.get() {
                    sink(
                        crate::diagnostics::DiagnosticEvent::MailRuleExecutionFailure {
                            code: err.code,
                        },
                    );
                }
                crate::storage::rules::IncomingRuleEffects::default()
            }
        }
    }

    pub(crate) fn apply_incoming_rules_to_message_ids(
        &mut self,
        account_id: &str,
        message_ids: &[String],
        now: chrono::DateTime<chrono::Utc>,
    ) -> crate::storage::rules::IncomingRuleEffects {
        let policy = self.archive_policy();
        match self
            .storage
            .apply_incoming_rules_to_message_ids_with_policy(account_id, message_ids, now, &policy)
        {
            Ok(effects) => effects,
            Err(err) => {
                if let Some(sink) = self.storage.diagnostics.get() {
                    sink(
                        crate::diagnostics::DiagnosticEvent::MailRuleExecutionFailure {
                            code: err.code,
                        },
                    );
                }
                crate::storage::rules::IncomingRuleEffects::default()
            }
        }
    }

    pub(crate) fn is_message_in_main_list(&self, message_id: &str) -> bool {
        self.storage.is_message_in_main_list(message_id)
    }

    pub(crate) fn set_email_tags(
        &mut self,
        request: &crate::mail::SetEmailTagsRequest,
        partial: bool,
    ) -> Result<crate::storage::tags::TagMutation, AppError> {
        for id in &request.email_ids {
            validate_email_id(id).map_err(|_| AppError::validation("emailIds"))?;
        }
        self.storage.set_email_tags(request, partial)
    }

    pub(crate) fn mark_scope_read(
        &mut self,
        scope: &crate::mail::MarkReadScope,
        account_ids: Option<&[String]>,
    ) -> Result<
        (
            u32,
            crate::storage::archives::ArchiveEffects,
            std::collections::BTreeSet<String>,
        ),
        AppError,
    > {
        for account_id in account_ids.into_iter().flatten() {
            validate_uuid(account_id, "accountIds")?;
        }
        self.storage.mark_scope_read(scope, account_ids)
    }

    pub(crate) fn pending_flag_changes(
        &mut self,
        account_id: &str,
        limit: usize,
    ) -> Result<Vec<crate::storage::PendingChange>, AppError> {
        self.storage.pending_changes(account_id, limit)
    }

    pub(crate) fn flag_change_current(
        &self,
        change: &crate::storage::PendingChange,
    ) -> Result<bool, AppError> {
        self.storage.flag_change_current(change)
    }

    pub(crate) fn finish_flag_changes(
        &mut self,
        changes: &[crate::storage::PendingChange],
    ) -> Result<usize, AppError> {
        self.storage.finish_changes(changes)
    }

    pub(crate) fn retry_flag_changes(
        &mut self,
        changes: &[crate::storage::PendingChange],
    ) -> Result<(), AppError> {
        self.storage.retry_changes(changes)
    }

    pub(crate) fn mark_folder_unflaggable(
        &mut self,
        changes: &[crate::storage::PendingChange],
    ) -> Result<usize, AppError> {
        self.storage.mark_folder_unflaggable(changes)
    }

    pub(crate) fn mark_folder_flaggable(&mut self, folder_id: &str) -> Result<(), AppError> {
        self.storage.mark_folder_flaggable(folder_id)
    }

    pub(crate) fn mark_flag_changes_local(
        &mut self,
        changes: &[crate::storage::PendingChange],
    ) -> Result<usize, AppError> {
        self.storage.mark_changes_local(changes)
    }

    pub(crate) fn is_message_sender_blocked(&self, message_id: &str) -> Result<bool, AppError> {
        self.storage.is_message_sender_blocked(message_id)
    }
}
