//! Microsoft Graph metadata & delta sync sharing MailX's worker, local cache,
//! backfill queue, and revision events. Bodies remain on demand via `$value`.
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use chrono::{DateTime, Duration, NaiveDate, SecondsFormat, Utc};
use tokio::time::Instant;

use super::{
    diagnostics::StoredMail,
    folders::FolderRecord,
    headers::MessageRecord,
    manager::{self, Outcome, Reconcile, Shared, SyncError, WorkerToken, with_store},
    messages::{
        FLAGGED_WINDOW_LIMIT, FULL_RECONCILE_INTERVAL, FolderMemory, FolderRound,
        RemoteCountSnapshot, UNSEEN_WINDOW_LIMIT, pulls_historical_flagged,
        pulls_historical_unseen, synthesized_flags,
    },
};
use crate::{
    AppError, ErrorCode,
    accounts::{
        AccountService,
        sync_plan::{GraphPlan, PlanError},
    },
    graph::{
        DeltaOutcome, GraphClient, GraphError, GraphFolder, GraphMessage, GraphMessageFilter,
        GraphRecipient,
    },
    imap::ImapError,
    mail::{FolderRole, MailAddress},
    net::http::KeptConnection,
    storage::{
        graph::{GraphFolderCursor, GraphItemRecord, UID_VALIDITY},
        messages::{FolderSyncCursor, SyncTarget},
    },
};

const WINDOW_DAYS: i64 = 30;
/// Maximum delta pages fetched per folder per polling round so a huge mailbox
/// makes steady progress without starving other folders.
const MAX_DELTA_PAGES_PER_ROUND: usize = 10;

pub(super) async fn sync_once(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    last_folder_refresh: &mut Option<Instant>,
    memory: &mut FolderMemory,
    reconcile: Reconcile,
    fast_folder_ids: Option<&HashSet<String>>,
    requested_folders: &HashSet<String>,
) -> Outcome {
    match round(
        shared,
        token,
        last_folder_refresh,
        memory,
        reconcile,
        fast_folder_ids,
        requested_folders,
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(error) => manager::from_sync_error(error),
    }
}

async fn round(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    last_folder_refresh: &mut Option<Instant>,
    memory: &mut FolderMemory,
    reconcile: Reconcile,
    fast_folder_ids: Option<&HashSet<String>>,
    requested_folders: &HashSet<String>,
) -> Result<Outcome, SyncError> {
    if reconcile.all {
        memory.clear();
    } else if reconcile.inbox {
        let account = token.account_id.clone();
        let source = token.source.clone();
        let inbox_ids = with_store(shared, token, move |service| {
            service.inbox_folder_ids(&account, &source)
        })
        .await?;
        for folder_id in inbox_ids {
            memory.remove(&folder_id);
        }
    }
    let id = token.account_id.clone();
    let plan = with_store(shared, token, move |service| Ok(service.graph_plan(&id))).await?;
    let plan = match plan {
        Ok(Some(plan)) if plan.mailbox_source_id == token.source => plan,
        Ok(_) => return Err(SyncError::Stale),
        Err(PlanError::CredentialMissing) => {
            return Ok(Outcome::Blocked(manager::failure(
                manager::SyncFailureCode::CredentialMissing,
                None,
                false,
            )));
        }
        Err(PlanError::CredentialUntrusted) => {
            return Ok(Outcome::Blocked(manager::failure(
                manager::SyncFailureCode::CredentialUntrusted,
                None,
                false,
            )));
        }
        Err(PlanError::Account(error)) => return Err(error.into()),
    };
    let client = GraphClient::from_plan(&plan);
    let do_list = fast_folder_ids.is_none() || manager::folders_due(*last_folder_refresh);
    let (mut all_targets, mut preserved, mut listed, mut counts) = if do_list {
        list_and_store_folders(
            shared,
            token,
            &client,
            requested_folders,
            last_folder_refresh,
        )
        .await?
    } else {
        let account = token.account_id.clone();
        let source = token.source.clone();
        let requested = requested_folders.clone();
        let (targets, preserved) = with_store(shared, token, move |service| {
            Ok((
                service.sync_folders_with_requested(&account, &source, &requested)?,
                service.on_demand_mirror_folder_ids(&account, &source)?,
            ))
        })
        .await?;
        (targets, preserved, false, HashMap::new())
    };
    let mut fast_targets: Option<Vec<(String, String)>> = match fast_folder_ids {
        Some(fast_ids) if !do_list => Some(
            all_targets
                .iter()
                .filter(|(folder_id, _)| fast_ids.contains(folder_id))
                .cloned()
                .collect(),
        ),
        _ => None,
    };
    if !do_list {
        let probe_targets = fast_targets.as_deref().unwrap_or(&all_targets);
        let mut missing_remote = false;
        for (_, remote_name) in probe_targets {
            match client.folder_counts(remote_name).await {
                Ok(pair) => {
                    counts.insert(remote_name.clone(), pair);
                }
                Err(GraphError::NotFound) => {
                    missing_remote = true;
                    break;
                }
                Err(err) => return Err(error(err).into()),
            }
        }
        if missing_remote {
            // A target folder disappeared or was renamed remotely; fall back
            // to a full directory listing in this same round so deleted folders
            // are pruned without surfacing a spurious error.
            let (fresh_targets, fresh_preserved, fresh_listed, fresh_counts) =
                list_and_store_folders(
                    shared,
                    token,
                    &client,
                    requested_folders,
                    last_folder_refresh,
                )
                .await?;
            all_targets = fresh_targets;
            preserved = fresh_preserved;
            listed = fresh_listed;
            counts = fresh_counts;
            fast_targets = None;
        }
    }
    memory.retain_targets(&all_targets);
    shared.reconcile_targets_with_preserved(token, &all_targets, &preserved, listed);
    let targets = fast_targets.unwrap_or(all_targets);
    let mut failure = None;
    for (folder_id, remote_name) in targets {
        shared.folder_update(token, &folder_id, |folder| {
            folder.phase = manager::FolderSyncPhase::Syncing;
            folder.failure = None;
        });
        let mut round = FolderRound::default();
        let result = sync_folder(
            shared,
            token,
            &client,
            &folder_id,
            &remote_name,
            counts.get(&remote_name).copied(),
            memory,
            reconcile,
            &mut round,
        )
        .await;
        shared.emit_rule_effects(&round.rule_effects);
        shared
            .announce(
                token,
                &folder_id,
                round.stored,
                round.arrivals,
                round.rule_effects.suppress_notification_ids,
            )
            .await;
        match result {
            Ok(()) => shared.folder_update(token, &folder_id, |folder| {
                folder.phase = manager::FolderSyncPhase::Idle;
                folder.last_synced_at =
                    Some(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true));
                folder.failure = None;
                if round.changed {
                    folder.data_revision = folder.data_revision.saturating_add(1);
                }
            }),
            Err(err) => {
                if matches!(err, SyncError::Imap(ImapError::Rejected)) {
                    *last_folder_refresh = None;
                }
                let outcome = manager::from_sync_error(err);
                let next = match outcome {
                    Outcome::Transient(failure) | Outcome::Partial(failure) => failure,
                    Outcome::Blocked(failure) => {
                        shared.folder_update(token, &folder_id, |folder| {
                            folder.phase = manager::FolderSyncPhase::Failed;
                            folder.failure = Some(failure.clone());
                            folder.failure_since.get_or_insert_with(|| {
                                Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
                            });
                            folder.data_revision = folder.data_revision.saturating_add(1);
                        });
                        return Ok(Outcome::Blocked(failure));
                    }
                    Outcome::OAuthRejected => return Ok(Outcome::OAuthRejected),
                    Outcome::Gone => return Err(SyncError::Stale),
                    Outcome::Synced => unreachable!(),
                };
                shared.folder_update(token, &folder_id, |folder| {
                    folder.phase = manager::FolderSyncPhase::Failed;
                    folder.failure = Some(next.clone());
                    if round.changed {
                        folder.data_revision = folder.data_revision.saturating_add(1);
                    }
                });
                failure.get_or_insert(next);
            }
        }
    }
    super::move_checks::Reader::Graph(&client)
        .run(shared, token)
        .await?;
    Ok(failure.map_or(Outcome::Synced, Outcome::Partial))
}

#[allow(clippy::type_complexity)]
async fn list_and_store_folders(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    client: &GraphClient,
    requested_folders: &HashSet<String>,
    last_folder_refresh: &mut Option<Instant>,
) -> Result<
    (
        Vec<(String, String)>,
        HashSet<String>,
        bool,
        HashMap<String, (u32, u32)>,
    ),
    SyncError,
> {
    let folders = client.list_folders().await.map_err(error)?;
    let records = folder_records(&folders);
    let (targets, preserved, listed) =
        manager::store_proxy_folders(shared, token, records, requested_folders).await?;
    *last_folder_refresh = Some(Instant::now());
    let counts: HashMap<_, _> = folders
        .into_iter()
        .map(|folder| (folder.id, (folder.unread, folder.total)))
        .collect();
    Ok((targets, preserved, listed, counts))
}

#[derive(Default)]
struct Supplement {
    unseen_items: Vec<GraphMessage>,
    unseen_complete: bool,
    flagged_items: Vec<GraphMessage>,
    flagged_complete: bool,
}

#[allow(clippy::too_many_arguments)]
async fn sync_folder(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    client: &GraphClient,
    folder_id: &str,
    remote_name: &str,
    counts: Option<(u32, u32)>,
    memory: &mut FolderMemory,
    reconcile: Reconcile,
    round: &mut FolderRound,
) -> Result<(), SyncError> {
    let started = Instant::now();
    // Forgotten until this round completes, so any failure forces full
    // reconciliation on the next round.
    let mut previous = memory.take_remote_counts(folder_id);
    let target = SyncTarget {
        account_id: token.account_id.clone(),
        mailbox_source_id: token.source.clone(),
        folder_id: folder_id.into(),
        uid_validity: UID_VALIDITY,
    };
    let now = Utc::now();
    let initial_since = (now.date_naive() - Duration::days(WINDOW_DAYS)).to_string();
    let global_window = shared.global_sync_window();
    let guard = target.clone();
    let account_id_for_window = token.account_id.clone();
    let today = now.date_naive();
    let (cursor, role, graph_cursor, scheduled, observation) =
        with_store(shared, token, move |service| {
            let Some(cursor) = service.ensure_generation(&guard, &initial_since)? else {
                return Ok((None, None, None, false, Default::default()));
            };
            let role = service.folder_role(
                &guard.account_id,
                &guard.mailbox_source_id,
                &guard.folder_id,
            )?;
            let mut scheduled = false;
            if cursor.created {
                let effective = service
                    .get(&account_id_for_window)?
                    .sync_window
                    .unwrap_or(global_window);
                if effective != crate::settings::SyncWindow::Days30 {
                    scheduled = service.schedule_account_backfill(
                        &account_id_for_window,
                        effective,
                        today,
                    )?;
                }
            }
            let graph_cursor = service.graph_folder_cursor(&guard)?;
            let observation = crate::storage::backup::cleanup::evidence::Observation::begin(
                service.storage(),
                &guard,
                now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            )?;
            Ok((Some(cursor), role, graph_cursor, scheduled, observation))
        })
        .await?;
    let (Some(cursor), Some(role)) = (cursor, role) else {
        return Err(SyncError::Stale);
    };
    if reconcile.inbox && role == FolderRole::Inbox {
        previous = None;
    }
    if scheduled {
        shared.emit_backfill_tasks();
    }
    let since = NaiveDate::parse_from_str(&cursor.window_start, "%Y-%m-%d")
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?
        .and_utc();

    let saved_cursor = graph_cursor.unwrap_or_default();
    let resume_link = saved_cursor
        .next_link
        .as_deref()
        .or(saved_cursor.delta_link.as_deref());
    let (delta, reset_performed) = match client
        .fetch_delta(
            remote_name,
            resume_link,
            resume_link.is_none().then_some(since),
            MAX_DELTA_PAGES_PER_ROUND,
        )
        .await
    {
        Ok(outcome) => (outcome, false),
        Err(GraphError::SyncStateInvalid) if resume_link.is_some() => {
            // Delta token expired (410 Gone / syncStateNotFound): clear only the
            // delta cursor and start a fresh delta pass, keeping graph_items UIDs intact.
            let guard = target.clone();
            let stamp = now.to_rfc3339_opts(SecondsFormat::Millis, true);
            with_store(shared, token, move |service| {
                service.clear_graph_folder_delta(&guard, &stamp)
            })
            .await?;
            let fresh = client
                .fetch_delta(remote_name, None, Some(since), MAX_DELTA_PAGES_PER_ROUND)
                .await
                .map_err(error)?;
            (fresh, true)
        }
        Err(err) => return Err(error(err).into()),
    };

    let delta_had_changes = cursor.created
        || reset_performed
        || delta.next_link.is_some()
        || !delta.upserted.is_empty()
        || !delta.removed_ids.is_empty();
    let can_reuse = match (previous, counts) {
        (Some(prev), Some((server_unread, server_total))) => {
            !delta_had_changes
                && prev.server_unread == server_unread
                && prev.server_total == server_total
                && started.duration_since(prev.reconciled_at) < FULL_RECONCILE_INTERVAL
        }
        _ => false,
    };

    let mut supplement = Supplement::default();
    let (effective_counts, reconciled_at) = if can_reuse {
        let prev = previous.expect("can_reuse requires previous snapshot");
        let total = counts.map(|(_, total)| total).unwrap_or(prev.server_total);
        (Some((prev.effective_unseen, total)), prev.reconciled_at)
    } else {
        let effective_counts = if let Some((server_unread, server_total)) = counts {
            let delta_has_unread = delta
                .upserted
                .iter()
                .any(|item| item.is_read == Some(false));
            let effective_unseen = if pulls_historical_unseen(role) {
                if (server_unread == 0 && !delta_has_unread)
                    || (server_total == 0 && delta.upserted.is_empty())
                {
                    supplement.unseen_complete = true;
                    0
                } else {
                    match client
                        .fetch_filtered_messages(
                            remote_name,
                            GraphMessageFilter::Unread,
                            UNSEEN_WINDOW_LIMIT,
                        )
                        .await
                        .map_err(error)?
                    {
                        Some(res) if !res.capped => {
                            let exact = u32::try_from(res.messages.len()).unwrap_or(server_unread);
                            supplement.unseen_items = res.messages;
                            supplement.unseen_complete = true;
                            exact
                        }
                        Some(res) => {
                            let fetched_len = u32::try_from(res.messages.len()).unwrap_or(u32::MAX);
                            let exact = res.total_count.unwrap_or(server_unread).max(fetched_len);
                            supplement.unseen_items = res.messages;
                            supplement.unseen_complete = false;
                            exact
                        }
                        None => server_unread,
                    }
                }
            } else {
                server_unread
            };

            if pulls_historical_flagged(role) {
                if server_total == 0 && delta.upserted.is_empty() {
                    supplement.flagged_complete = true;
                } else if let Some(res) = client
                    .fetch_filtered_messages(
                        remote_name,
                        GraphMessageFilter::Flagged,
                        FLAGGED_WINDOW_LIMIT,
                    )
                    .await
                    .map_err(error)?
                {
                    supplement.flagged_complete = !res.capped;
                    supplement.flagged_items = res.messages;
                }
            }
            Some((effective_unseen, server_total))
        } else {
            None
        };
        (effective_counts, started)
    };

    let full_window_reconcile = (resume_link.is_none() || reset_performed)
        && delta.delta_link.is_some()
        && delta.next_link.is_none();
    let current_lists = !reset_performed
        && saved_cursor.next_link.is_none()
        && delta.next_link.is_none()
        && delta.delta_link.is_some();
    let next_cursor = GraphFolderCursor {
        delta_link: delta.delta_link.clone().or(if reset_performed {
            None
        } else {
            saved_cursor.delta_link
        }),
        next_link: delta.next_link.clone(),
        backfill_cutoff: saved_cursor
            .backfill_cutoff
            .or_else(|| Some(cursor.window_start.clone())),
    };
    let guard = target.clone();
    let (stored, waiting_unread) = with_store(shared, token, move |service| {
        let result = store_delta(
            service,
            &guard,
            &cursor,
            &delta,
            &supplement,
            &next_cursor,
            full_window_reconcile,
            effective_counts,
            now,
        )?;
        // Only complete, fresh current-list responses can confirm an item.
        // Never accept a delta event or a cursor rebuild as an enumeration.
        if current_lists {
            let unread = supplement
                .unseen_items
                .iter()
                .filter(|_| supplement.unseen_complete);
            let flagged = supplement
                .flagged_items
                .iter()
                .filter(|_| supplement.flagged_complete);
            observation.finish_list(
                service.storage(),
                &guard,
                unread
                    .chain(flagged)
                    .filter(|item| !delta.removed_ids.contains(&item.id))
                    .filter_map(|item| Some((item.id.as_str(), item.change_key.as_deref()?))),
            )?;
        }
        Ok(result)
    })
    .await?;
    round.changed = stored.changed;
    round.arrivals = stored.arrivals;
    round.stored = stored.stored;
    round.rule_effects = stored.rule_effects;
    if !waiting_unread
        && let (Some((server_unread, server_total)), Some((effective_unseen, _))) =
            (counts, effective_counts)
    {
        memory.insert_remote_counts(
            folder_id.to_owned(),
            RemoteCountSnapshot {
                server_unread,
                server_total,
                effective_unseen,
                reconciled_at,
            },
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn store_delta(
    service: &mut AccountService,
    target: &SyncTarget,
    cursor: &FolderSyncCursor,
    delta: &DeltaOutcome,
    supplement: &Supplement,
    next_cursor: &GraphFolderCursor,
    full_window_reconcile: bool,
    counts: Option<(u32, u32)>,
    now: DateTime<Utc>,
) -> Result<(FolderRound, bool), AppError> {
    let mut round = FolderRound {
        changed: cursor.created,
        ..FolderRound::default()
    };
    let checked = |value: Option<usize>| value.ok_or_else(|| AppError::new(ErrorCode::Conflict));
    if let Some((unread, total)) = counts {
        round.changed |= checked(service.update_folder_counts(
            &target.account_id,
            &target.mailbox_source_id,
            &target.folder_id,
            unread,
            total,
        )?)? > 0;
    }

    let cached = service.cached_uids(target)?;
    let cached_ids: HashSet<_> = cached.iter().map(|item| item.uid).collect();
    let cached_flags: HashMap<u32, (bool, bool, bool, bool, bool)> = cached
        .iter()
        .map(|item| {
            (
                item.uid,
                (
                    item.is_read,
                    item.is_flagged,
                    item.is_draft,
                    item.is_replied,
                    item.is_forwarded,
                ),
            )
        })
        .collect();
    let previous_highest =
        service.folder_seq_highest_uid(&target.folder_id, crate::mail::PROXY_GENERATION)?;

    // Process explicit `@removed` delta tombstones first.
    let mut deleted_uids: HashSet<u32> = HashSet::new();
    if !delta.removed_ids.is_empty() {
        let removed_uids = service.graph_uids_for_remote_ids(target, &delta.removed_ids)?;
        if !removed_uids.is_empty() {
            deleted_uids.extend(removed_uids.iter().copied());
            round.changed |= checked(service.mark_deleted(target, &removed_uids)?)? > 0;
        }
    }

    let removed_remote_ids: HashSet<&str> = delta.removed_ids.iter().map(String::as_str).collect();
    let hot_ids: HashSet<&str> = delta.upserted.iter().map(|item| item.id.as_str()).collect();
    let unseen_remote_ids: HashSet<&str> = supplement
        .unseen_items
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    let flagged_remote_ids: HashSet<&str> = supplement
        .flagged_items
        .iter()
        .map(|item| item.id.as_str())
        .collect();

    let mut combined: Vec<&GraphMessage> = Vec::with_capacity(
        delta.upserted.len() + supplement.unseen_items.len() + supplement.flagged_items.len(),
    );
    let mut seen_ids: HashSet<&str> = HashSet::new();
    for item in &delta.upserted {
        if seen_ids.insert(item.id.as_str()) {
            combined.push(item);
        }
    }
    for item in supplement
        .unseen_items
        .iter()
        .chain(supplement.flagged_items.iter())
    {
        if !removed_remote_ids.contains(item.id.as_str()) && seen_ids.insert(item.id.as_str()) {
            combined.push(item);
        }
    }

    let assigned = service
        .graph_observed(target, combined.iter().copied().map(observation))?
        .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
    round.changed |= assigned.iter().any(|item| item.version_changed);

    // If this round completed a full windowed enumeration (initial sync or post-410 reset),
    // reconcile any locally cached messages in the active window that disappeared remotely.
    if full_window_reconcile {
        let remote: HashSet<_> = combined.iter().map(|item| item.id.as_str()).collect();
        let mut deleted = Vec::new();
        for cached_item in &cached {
            if cached_item.received_at.as_str() >= cursor.window_start.as_str()
                && !deleted_uids.contains(&cached_item.uid)
                && let Some(item) = service.graph_item(target, cached_item.uid)?
                && !remote.contains(item.item_id.as_str())
            {
                deleted.push(cached_item.uid);
            }
        }
        if !deleted.is_empty() {
            deleted_uids.extend(deleted.iter().copied());
            round.changed |= checked(service.mark_deleted(target, &deleted)?)? > 0;
        }
    }

    let hot_assigned_uids: HashSet<u32> = combined
        .iter()
        .zip(&assigned)
        .filter(|(item, _)| hot_ids.contains(item.id.as_str()))
        .map(|(_, mapped)| mapped.uid)
        .collect();

    let new_records: Vec<_> = combined
        .iter()
        .zip(&assigned)
        .filter(|(_, assigned)| !cached_ids.contains(&assigned.uid))
        .map(|(item, assigned)| message_record(assigned.uid, item, now))
        .collect();

    let mut flags_updates: Vec<(u32, Vec<String>)> = combined
        .iter()
        .zip(&assigned)
        .filter(|(item, _)| {
            item.is_read.is_some()
                || item.is_flagged.is_some()
                || item.is_draft.is_some()
                || supplement.unseen_complete
                || supplement.flagged_complete
        })
        .map(|(item, assigned)| {
            let baseline = cached_flags
                .get(&assigned.uid)
                .copied()
                .unwrap_or((false, false, false, false, false));
            let is_read = item.is_read.unwrap_or_else(|| {
                if supplement.unseen_complete {
                    !unseen_remote_ids.contains(item.id.as_str())
                } else {
                    baseline.0
                }
            });
            let is_flagged = item.is_flagged.unwrap_or_else(|| {
                if supplement.flagged_complete {
                    flagged_remote_ids.contains(item.id.as_str())
                } else {
                    baseline.1
                }
            });
            let is_draft = item.is_draft.unwrap_or(baseline.2);
            (
                assigned.uid,
                synthesized_flags(is_read, is_flagged, is_draft, baseline.3, baseline.4),
            )
        })
        .collect();

    // Converge locally cached out-of-window unread / starred messages that an
    // authoritative uncapped supplement query no longer reports.
    if supplement.unseen_complete || supplement.flagged_complete {
        let updated_uids: HashSet<u32> = flags_updates.iter().map(|(uid, _)| *uid).collect();
        for cached_item in &cached {
            if deleted_uids.contains(&cached_item.uid) || updated_uids.contains(&cached_item.uid) {
                continue;
            }
            let check_unseen = supplement.unseen_complete && !cached_item.is_read;
            let check_flagged = supplement.flagged_complete && cached_item.is_flagged;
            if !check_unseen && !check_flagged {
                continue;
            }
            let Some(remote_item) = service.graph_item(target, cached_item.uid)? else {
                continue;
            };
            let item_id = remote_item.item_id.as_str();
            if removed_remote_ids.contains(item_id) {
                continue;
            }
            let next_read = if check_unseen && !unseen_remote_ids.contains(item_id) {
                true
            } else {
                cached_item.is_read
            };
            let next_flagged = if check_flagged && !flagged_remote_ids.contains(item_id) {
                false
            } else {
                cached_item.is_flagged
            };
            if (next_read, next_flagged) != (cached_item.is_read, cached_item.is_flagged) {
                flags_updates.push((
                    cached_item.uid,
                    synthesized_flags(
                        next_read,
                        next_flagged,
                        cached_item.is_draft,
                        cached_item.is_replied,
                        cached_item.is_forwarded,
                    ),
                ));
            }
        }
    }

    let highest = assigned
        .iter()
        .map(|item| item.uid)
        .max()
        .unwrap_or(0)
        .max(previous_highest);

    let capped = next_cursor.next_link.is_some();
    checked(service.begin_backfill(target, capped)?)?;
    if !new_records.is_empty() {
        round.changed |= checked(service.store_message_batch(target, &new_records, highest)?)? > 0;
    }
    if !flags_updates.is_empty() {
        round.changed |= checked(service.apply_flags(target, &flags_updates)?)? > 0;
    }

    // Populate list previews directly from Graph's `bodyPreview` without extra MIME fetches.
    let mut previews = HashMap::new();
    for (item, mapped) in combined.iter().zip(&assigned) {
        if !item.body_preview.trim().is_empty()
            && let Some(id) = service.graph_message_id(target, mapped.uid)?
        {
            previews.insert(id, crate::mail::render::preview(Some(&item.body_preview)));
        }
    }
    if !previews.is_empty() {
        let ids = previews.keys().cloned().collect::<Vec<_>>();
        let outcomes: Vec<_> = service
            .preview_targets(&ids)?
            .into_iter()
            .map(|identity| {
                let preview = previews
                    .remove(&identity.message_id)
                    .filter(|value| !value.is_empty());
                crate::storage::previews::PreviewOutcome { identity, preview }
            })
            .collect();
        round.changed |= !service.preview_commit(&outcomes)?.is_empty();
    }

    checked(service.finish_backfill(target, capped)?)?;
    let stamp = now.to_rfc3339_opts(SecondsFormat::Millis, true);
    if !service.set_graph_folder_cursor(target, next_cursor, &stamp)? {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    round.changed |= !cursor.backfill_done || cursor.window_capped != capped;
    round.changed |= checked(service.reconcile_sent_folder(
        &target.account_id,
        &target.mailbox_source_id,
        &target.folder_id,
    )?)? > 0;

    let comparable = !cursor.created && cursor.backfill_done;
    // Only hot-window delta additions can trigger incoming rules and new-mail
    // notifications; out-of-window historical unread/flagged supplements must not.
    let is_newer =
        |item: &MessageRecord| item.uid > previous_highest && hot_assigned_uids.contains(&item.uid);
    let arrival_since = (now - Duration::hours(24)).to_rfc3339_opts(SecondsFormat::Millis, true);
    round.stored = StoredMail::count(
        &new_records,
        comparable.then_some(&is_newer),
        &arrival_since,
    );
    if comparable {
        let arrived: Vec<_> = new_records
            .iter()
            .filter(|item| is_newer(item))
            .map(|item| item.uid)
            .collect();
        if !arrived.is_empty() {
            let rule_effects = service.apply_incoming_rules_to_uids(target, &arrived, now);
            let arrivals = service.new_arrivals(target, &arrived, &arrival_since)?;
            round.changed |= rule_effects.affected.changed_count > 0;
            round.rule_effects = rule_effects;
            round.arrivals = arrivals;
        }
    }
    let waiting_unread =
        service.folder_has_pending_unread_changes(&target.account_id, &target.folder_id)?;
    Ok((round, waiting_unread))
}

pub(super) fn flags(item: &GraphMessage) -> Vec<String> {
    merged_flags(item, (false, false, false))
}

fn merged_flags(item: &GraphMessage, baseline: (bool, bool, bool)) -> Vec<String> {
    let mut out = Vec::new();
    if item.is_read.unwrap_or(baseline.0) {
        out.push("\\Seen".into());
    }
    if item.is_flagged.unwrap_or(baseline.1) {
        out.push("\\Flagged".into());
    }
    if item.is_draft.unwrap_or(baseline.2) {
        out.push("\\Draft".into());
    }
    out
}

fn identifier(value: &str) -> Option<String> {
    let value = value.trim().trim_start_matches('<').trim_end_matches('>');
    (!value.is_empty() && value.len() <= 998 && !value.chars().any(char::is_whitespace))
        .then(|| value.to_owned())
}

fn to_mail_address(recipient: &GraphRecipient) -> MailAddress {
    MailAddress {
        name: recipient
            .name
            .as_deref()
            .and_then(crate::mail::encoded_word::decode_display_name),
        address: recipient.address.clone(),
    }
}

pub(super) fn observation(
    item: &GraphMessage,
) -> (
    &String,
    &Option<String>,
    crate::storage::exchange::Observation<'_>,
) {
    (
        &item.id,
        &item.change_key,
        crate::storage::exchange::Observation {
            received_at: item.received_at,
            sent_at: item.sent_at,
            subject: (!item.subject.is_empty()).then_some(item.subject.as_str()),
            header: item.internet_message_id.as_deref().and_then(identifier),
            preview: (!item.body_preview.is_empty()).then_some(item.body_preview.as_str()),
            size: None,
            attachments: item.has_attachments,
        },
    )
}

pub(super) fn message_record(uid: u32, item: &GraphMessage, now: DateTime<Utc>) -> MessageRecord {
    let from_name = item
        .from
        .as_ref()
        .and_then(|from| to_mail_address(from).name);
    let from_address = item
        .from
        .as_ref()
        .map(|from| from.address.clone())
        .unwrap_or_default();
    let in_reply_to = item.in_reply_to.as_deref().and_then(identifier);
    let list_unsubscribe = item.list_unsubscribe.clone();
    let (detected_category, is_code_candidate) =
        crate::mail::category::classify_message(crate::mail::category::ClassificationInput {
            from_address: &from_address,
            from_name: from_name.as_deref(),
            subject: &item.subject,
            in_reply_to_present: in_reply_to.is_some(),
            list_unsubscribe: list_unsubscribe.as_deref(),
            ..Default::default()
        });
    let references_header = {
        let joined: Vec<String> = item
            .references
            .iter()
            .filter_map(|r| identifier(r))
            .collect();
        (!joined.is_empty()).then(|| joined.join(" "))
    };
    MessageRecord {
        uid,
        message_id_header: item.internet_message_id.as_deref().and_then(identifier),
        original_message_id: None,
        provider_identity: None,
        server_received_at: item.received_at.is_some(),
        sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
        in_reply_to,
        references_header,
        subject: item.subject.clone(),
        from_name,
        from_address,
        to_addresses: item.to.iter().map(to_mail_address).collect(),
        cc_addresses: item.cc.iter().map(to_mail_address).collect(),
        reply_to_addresses: Vec::new(),
        received_at: item
            .received_at
            .unwrap_or(now)
            .to_rfc3339_opts(SecondsFormat::Millis, true),
        sent_at: item
            .sent_at
            .map(|sent| sent.to_rfc3339_opts(SecondsFormat::Millis, true)),
        size: None,
        is_read: item.is_read.unwrap_or(false),
        is_flagged: item.is_flagged.unwrap_or(false),
        flags: flags(item),
        has_attachment: item.has_attachments.unwrap_or(false),
        detected_category,
        is_code_candidate,
        list_unsubscribe,
    }
}

fn folder_records(folders: &[GraphFolder]) -> Vec<FolderRecord> {
    let ids: HashSet<_> = folders.iter().map(|folder| folder.id.as_str()).collect();
    let parents: HashMap<_, _> = folders
        .iter()
        .map(|folder| {
            (
                folder.id.as_str(),
                folder
                    .parent_id
                    .as_deref()
                    .filter(|parent| ids.contains(parent)),
            )
        })
        .collect();
    folders
        .iter()
        .map(|folder| FolderRecord {
            remote_name: folder.id.clone(),
            parent_remote_name: {
                let direct = parents[folder.id.as_str()];
                let mut parent = direct;
                let mut visited = HashSet::from([folder.id.as_str()]);
                let mut valid = true;
                while let Some(id) = parent {
                    if !visited.insert(id) {
                        valid = false;
                        break;
                    }
                    parent = parents.get(id).copied().flatten();
                }
                if valid {
                    direct.map(str::to_owned)
                } else {
                    None
                }
            },
            name: folder.name.clone(),
            delimiter: None,
            role: folder.role,
            selectable: true,
            attributes: Vec::new(),
            status: None,
        })
        .collect()
}

pub(crate) fn error(error: GraphError) -> ImapError {
    match error {
        GraphError::SignInRequired => ImapError::SignInRequired,
        GraphError::Authentication => ImapError::OAuthRejected,
        GraphError::Forbidden => ImapError::ProviderPolicy,
        GraphError::Proxy => ImapError::Net(crate::net::NetError::Proxy(
            "Microsoft Graph proxy connection failed".into(),
        )),
        GraphError::Timeout => ImapError::Timeout,
        GraphError::TooLarge => ImapError::TooLarge,
        GraphError::NotFound => ImapError::Mailbox("Microsoft Graph item no longer exists".into()),
        GraphError::RateLimited | GraphError::Server(_) | GraphError::Network => ImapError::Net(
            crate::net::NetError::Connect("Microsoft Graph temporarily unavailable".into()),
        ),
        GraphError::SyncStateInvalid
        | GraphError::InvalidRecipient
        | GraphError::BadRequest
        | GraphError::FolderAlreadyExists
        | GraphError::FolderRejected
        | GraphError::DataMarkFailed
        | GraphError::Unknown
        | GraphError::Protocol => ImapError::Protocol("Microsoft Graph request failed".into()),
    }
}

pub(crate) async fn fetch_mime(
    plan: &GraphPlan,
    item: &GraphItemRecord,
    limit: usize,
) -> Result<Option<Vec<u8>>, ImapError> {
    // Verification-code reads do not pass through the body scheduler.
    let mut attempt = crate::mail::MimeAttempt::default();
    let mut kept = KeptConnection::default();
    let result = fetch_mime_bounded(plan, item, limit, None, &mut kept, &mut attempt).await;
    if attempt.refresh_auth {
        return fetch_mime_bounded(plan, item, limit, None, &mut kept, &mut attempt).await;
    }
    result
}

pub(crate) async fn fetch_mime_bounded(
    plan: &GraphPlan,
    item: &GraphItemRecord,
    limit: usize,
    timeouts: Option<(std::time::Duration, std::time::Duration)>,
    kept: &mut KeptConnection,
    attempt: &mut crate::mail::MimeAttempt,
) -> Result<Option<Vec<u8>>, ImapError> {
    let client = GraphClient::from_plan(plan);
    let fut = client.fetch_mime(
        &item.item_id,
        limit,
        kept,
        item.change_key.as_deref(),
        attempt,
    );
    let fetched = match timeouts {
        Some((_, fetch_timeout)) => tokio::time::timeout(fetch_timeout, fut)
            .await
            .map_err(|_| ImapError::Timeout)?,
        None => fut.await,
    };
    match fetched {
        Ok(raw) => Ok(Some(raw)),
        Err(GraphError::NotFound) => Ok(None),
        Err(failure) => Err(error(failure)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        events::{CoreEvent, NewMail},
        graph::tests::{MockReply, create_test_graph_account, spawn_mock_graph},
        mail::{
            EmailListQuery, MailRuleActions, MailRuleCondition, MailRuleMatchMode, MailRuleTextOp,
            UpsertMailRuleRequest,
        },
        secrets::test_support::MemorySecrets,
        storage::Flag,
    };
    use serde_json::json;
    use std::sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    };
    use tempfile::TempDir;

    #[test]
    fn names_left_undecoded_by_the_server_are_decoded() {
        let recipient = |name: Option<&str>| GraphRecipient {
            name: name.map(str::to_owned),
            address: "a@example.com".into(),
        };
        for (sent, expected) in [
            (Some("Example=?UTF-8?B?5a6i5pyN?="), Some("Example客服")),
            (Some("Lin"), Some("Lin")),
            (None, None),
        ] {
            let address = to_mail_address(&recipient(sent));
            assert_eq!(address.name.as_deref(), expected);
            assert_eq!(address.address, "a@example.com");
        }
    }

    struct GraphFixture {
        _dir: TempDir,
        service: Arc<Mutex<AccountService>>,
        shared: Arc<Shared>,
        token: WorkerToken,
        new_mail: Arc<Mutex<Vec<NewMail>>>,
    }

    fn build_fixture(base: &url::Url) -> GraphFixture {
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = create_test_graph_account(&mut service, base);
        let service = Arc::new(Mutex::new(service));
        let new_mail = Arc::new(Mutex::new(Vec::new()));
        let arrived = new_mail.clone();
        let shared = Shared::test_shared(
            &service,
            Arc::new(move |event: &CoreEvent| {
                if let CoreEvent::NewMail(mail) = event {
                    arrived.lock().unwrap().push(mail.clone());
                }
            }),
        );
        let token = WorkerToken::test_token(
            account.id.clone(),
            account.mailbox_source_id.clone(),
            crate::accounts::backend::MailBackend::Graph,
            account.revision,
        );
        shared.test_init_account(&account.id, &account.mailbox_source_id);
        GraphFixture {
            _dir: dir,
            service,
            shared,
            token,
            new_mail,
        }
    }

    #[tokio::test]
    async fn ghost_unread_reconciles_to_zero_and_quiet_round_reuses_memory_without_extra_requests()
    {
        let recent_iso =
            (Utc::now() - Duration::hours(2)).to_rfc3339_opts(SecondsFormat::Secs, true);
        let recent_ref = recent_iso.clone();
        let (base, recorded) = spawn_mock_graph(move |req, base| match (req.method.as_str(), req.path.as_str()) {
            ("POST", "/oauth/token") => MockReply::json(
                200,
                json!({
                    "access_token": "test-graph-token",
                    "token_type": "Bearer",
                    "expires_in": 3600,
                    "refresh_token": "test-refresh-token"
                }),
            ),
            ("POST", "/v1.0/$batch") => MockReply::json(
                200,
                json!({
                    "responses": [
                        { "id": "inbox", "status": 200, "body": { "id": "f-inbox" } },
                        { "id": "sentitems", "status": 200, "body": { "id": "f-sent" } },
                        { "id": "junkemail", "status": 200, "body": { "id": "f-junk" } }
                    ]
                }),
            ),
            ("GET", p) if p.starts_with("/v1.0/me/mailFolders?") => MockReply::json(
                200,
                json!({
                    "value": [
                        { "id": "f-inbox", "displayName": "Inbox", "childFolderCount": 0, "unreadItemCount": 5, "totalItemCount": 1 },
                        { "id": "f-sent", "displayName": "Sent Items", "childFolderCount": 0, "unreadItemCount": 0, "totalItemCount": 1 },
                        { "id": "f-junk", "displayName": "Junk Email", "childFolderCount": 0, "unreadItemCount": 4, "totalItemCount": 4 }
                    ]
                }),
            ),
            ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-inbox?$select=") => MockReply::json(
                200,
                json!({ "unreadItemCount": 5, "totalItemCount": 1 }),
            ),
            ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-inbox/messages/delta?") && p.contains("dt-1") => {
                MockReply::json(
                    200,
                    json!({
                        "value": [],
                        "@odata.deltaLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?$deltatoken=dt-1")
                    }),
                )
            }
            ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-inbox/messages/delta?") => {
                MockReply::json(
                    200,
                    json!({
                        "value": [{
                            "id": "m-read",
                            "changeKey": "ck-1",
                            "subject": "Already read",
                            "receivedDateTime": recent_ref,
                            "isRead": true,
                            "flag": { "flagStatus": "notFlagged" }
                        }],
                        "@odata.deltaLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?$deltatoken=dt-1")
                    }),
                )
            }
            ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-sent/messages/delta?")
                || p.starts_with("/v1.0/me/mailFolders/f-junk/messages/delta?") =>
            {
                MockReply::json(
                    200,
                    json!({
                        "value": [],
                        "@odata.deltaLink": format!("{base}/me/mailFolders/other/messages/delta?$deltatoken=dt-other")
                    }),
                )
            }
            ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-inbox/messages?")
                || p.starts_with("/v1.0/me/mailFolders/f-sent/messages?") =>
            {
                MockReply::json(200, json!({ "@odata.count": 0, "value": [] }))
            }
            _ => MockReply::empty(404),
        })
        .await;

        let f = build_fixture(&base);
        let mut last_refresh = None;
        let mut memory = FolderMemory::new();
        let outcome = sync_once(
            &f.shared,
            &f.token,
            &mut last_refresh,
            &mut memory,
            Reconcile::default(),
            None,
            &HashSet::new(),
        )
        .await;
        let kind = match &outcome {
            Outcome::Synced => "Synced",
            Outcome::Partial(f) => panic!("Partial({f:?}), log: {:?}", recorded.lock().unwrap()),
            Outcome::Transient(f) => {
                panic!("Transient({f:?}), log: {:?}", recorded.lock().unwrap())
            }
            Outcome::Blocked(f) => panic!("Blocked({f:?}), log: {:?}", recorded.lock().unwrap()),
            Outcome::OAuthRejected => panic!("OAuthRejected"),
            Outcome::Gone => panic!("Gone"),
        };
        assert_eq!(kind, "Synced");

        let folders = f
            .service
            .lock()
            .unwrap()
            .mail_folders(&f.token.account_id)
            .unwrap();
        let inbox = folders
            .iter()
            .find(|folder| folder.role == FolderRole::Inbox)
            .unwrap()
            .clone();
        let junk = folders
            .iter()
            .find(|folder| folder.role == FolderRole::Junk)
            .unwrap()
            .clone();
        // Ghost unread 5 on Inbox reconciles to 0; Junk skips filtered reconciliation.
        assert_eq!(inbox.unread_count, 0);
        assert_eq!(junk.unread_count, 4);

        {
            let log = recorded.lock().unwrap();
            assert!(!log.iter().any(|r| r.path.contains("/f-junk/messages?")));
            assert!(!log.iter().any(|r| r.path.contains("/f-sent/messages?")
                && (r.path.contains("isRead+eq+false") || r.path.contains("isRead%20eq%20false"))));
        }

        // Round 2: fast quiet round on Inbox with server still reporting ghost unread 5.
        let rev_before = f
            .shared
            .test_folder_revision(&f.token.account_id, &inbox.id);
        let count_before = recorded.lock().unwrap().len();
        let fast = HashSet::from([inbox.id.clone()]);
        let outcome = sync_once(
            &f.shared,
            &f.token,
            &mut last_refresh,
            &mut memory,
            Reconcile::default(),
            Some(&fast),
            &HashSet::new(),
        )
        .await;
        assert!(matches!(outcome, Outcome::Synced));
        let rev_after = f
            .shared
            .test_folder_revision(&f.token.account_id, &inbox.id);
        assert_eq!(rev_before, rev_after);
        assert_eq!(
            f.service
                .lock()
                .unwrap()
                .mail_folders(&f.token.account_id)
                .unwrap()
                .into_iter()
                .find(|folder| folder.id == inbox.id)
                .unwrap()
                .unread_count,
            0
        );
        {
            let log = recorded.lock().unwrap();
            assert!(
                !log[count_before..]
                    .iter()
                    .any(|r| r.path.contains("/f-inbox/messages?")),
                "quiet round must reuse FolderMemory without extra filtered requests"
            );
        }

        // Round 3: explicit `reconcile.inbox` forces a fresh filtered unread check.
        let count_before = recorded.lock().unwrap().len();
        let outcome = sync_once(
            &f.shared,
            &f.token,
            &mut last_refresh,
            &mut memory,
            Reconcile {
                all: false,
                inbox: true,
            },
            Some(&fast),
            &HashSet::new(),
        )
        .await;
        assert!(matches!(outcome, Outcome::Synced));
        assert!(
            recorded.lock().unwrap()[count_before..]
                .iter()
                .any(|r| r.path.contains("/f-inbox/messages?")
                    && (r.path.contains("isRead+eq+false")
                        || r.path.contains("isRead%20eq%20false")))
        );
    }

    #[tokio::test]
    async fn out_of_window_unread_and_starred_pull_converge_without_rules_or_new_mail() {
        let phase = Arc::new(AtomicU32::new(1));
        let phase_ref = phase.clone();
        let recent_iso =
            (Utc::now() - Duration::hours(1)).to_rfc3339_opts(SecondsFormat::Secs, true);
        let old_iso = (Utc::now() - Duration::days(90)).to_rfc3339_opts(SecondsFormat::Secs, true);

        let (base, _) = spawn_mock_graph(move |req, base| {
            let step = phase_ref.load(Ordering::SeqCst);
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/oauth/token") => MockReply::json(
                    200,
                    json!({
                        "access_token": "test-graph-token",
                        "token_type": "Bearer",
                        "expires_in": 3600,
                        "refresh_token": "test-refresh-token"
                    }),
                ),
                ("POST", "/v1.0/$batch") => MockReply::json(
                    200,
                    json!({
                        "responses": [
                            { "id": "inbox", "status": 200, "body": { "id": "f-inbox" } }
                        ]
                    }),
                ),
                ("GET", p) if p.starts_with("/v1.0/me/mailFolders?") => {
                    let unread = if step == 2 { 1 } else { 0 };
                    MockReply::json(
                        200,
                        json!({
                            "value": [{
                                "id": "f-inbox",
                                "displayName": "Inbox",
                                "childFolderCount": 0,
                                "unreadItemCount": unread,
                                "totalItemCount": 3
                            }]
                        }),
                    )
                }
                ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-inbox?$select=") => {
                    let unread = if step == 2 { 1 } else { 0 };
                    MockReply::json(200, json!({ "unreadItemCount": unread, "totalItemCount": 3 }))
                }
                ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-inbox/messages/delta?") && p.contains("dt-init") => {
                    MockReply::json(
                        200,
                        json!({
                            "value": [],
                            "@odata.deltaLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?$deltatoken=dt-init")
                        }),
                    )
                }
                ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-inbox/messages/delta?") => {
                    MockReply::json(
                        200,
                        json!({
                            "value": [{
                                "id": "m-recent",
                                "changeKey": "ck-r1",
                                "subject": "Recent read",
                                "receivedDateTime": recent_iso,
                                "isRead": true,
                                "flag": { "flagStatus": "notFlagged" }
                            }],
                            "@odata.deltaLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?$deltatoken=dt-init")
                        }),
                    )
                }
                ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-inbox/messages?")
                    && (p.contains("isRead+eq+false") || p.contains("isRead%20eq%20false")) =>
                {
                    if step == 2 {
                        MockReply::json(
                            200,
                            json!({
                                "@odata.count": 1,
                                "value": [{
                                    "id": "m-old-unread",
                                    "changeKey": "ck-u1",
                                    "subject": "Old Unread",
                                    "bodyPreview": "Historical preview text",
                                    "from": { "emailAddress": { "address": "old-sender@example.com" } },
                                    "receivedDateTime": old_iso,
                                    "isRead": false,
                                    "flag": { "flagStatus": "notFlagged" }
                                }]
                            }),
                        )
                    } else {
                        MockReply::json(200, json!({ "@odata.count": 0, "value": [] }))
                    }
                }
                ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-inbox/messages?") && p.contains("flagStatus") => {
                    if step == 2 {
                        MockReply::json(
                            200,
                            json!({
                                "@odata.count": 1,
                                "value": [{
                                    "id": "m-old-star",
                                    "changeKey": "ck-s1",
                                    "subject": "Old Starred",
                                    "bodyPreview": "Historical star preview",
                                    "receivedDateTime": old_iso,
                                    "isRead": true,
                                    "flag": { "flagStatus": "flagged" }
                                }]
                            }),
                        )
                    } else {
                        MockReply::json(200, json!({ "@odata.count": 0, "value": [] }))
                    }
                }
                _ => MockReply::empty(404),
            }
        })
        .await;

        let f = build_fixture(&base);
        let mut last_refresh = None;
        let mut memory = FolderMemory::new();

        // Round 1: initial sync establishes `backfill_done = true`.
        let outcome = sync_once(
            &f.shared,
            &f.token,
            &mut last_refresh,
            &mut memory,
            Reconcile::default(),
            None,
            &HashSet::new(),
        )
        .await;
        assert!(matches!(outcome, Outcome::Synced));

        let inbox_id = f
            .service
            .lock()
            .unwrap()
            .mail_folders(&f.token.account_id)
            .unwrap()
            .into_iter()
            .find(|folder| folder.role == FolderRole::Inbox)
            .unwrap()
            .id;

        // Add an incoming rule that would mark any newly arriving email from old-sender as read.
        f.service
            .lock()
            .unwrap()
            .storage_mut()
            .upsert_mail_rule(&UpsertMailRuleRequest {
                id: None,
                name: "Auto read old sender".into(),
                enabled: true,
                account_id: Some(f.token.account_id.clone()),
                match_mode: MailRuleMatchMode::All,
                conditions: vec![MailRuleCondition::From {
                    op: MailRuleTextOp::Contains,
                    values: vec!["old-sender@example.com".into()],
                }],
                actions: MailRuleActions {
                    mark_read: true,
                    ..Default::default()
                },
                stop_processing: true,
                keep_unresolved_folder: false,
            })
            .unwrap();

        // Round 2: pull out-of-window unread + starred messages via supplement.
        phase.store(2, Ordering::SeqCst);
        let outcome = sync_once(
            &f.shared,
            &f.token,
            &mut last_refresh,
            &mut memory,
            Reconcile {
                all: true,
                inbox: false,
            },
            None,
            &HashSet::new(),
        )
        .await;
        assert!(matches!(outcome, Outcome::Synced));
        assert!(
            f.new_mail.lock().unwrap().is_empty(),
            "out-of-window historical unread must never emit NewMail notifications"
        );

        let listed = f
            .service
            .lock()
            .unwrap()
            .list_emails(
                &serde_json::from_value::<EmailListQuery>(json!({ "folderId": inbox_id })).unwrap(),
            )
            .unwrap()
            .items;
        let old_unread = listed.iter().find(|m| m.subject == "Old Unread").unwrap();
        let old_star = listed.iter().find(|m| m.subject == "Old Starred").unwrap();
        assert!(
            !old_unread.is_read,
            "incoming rule must not run on historical supplement mail"
        );
        assert_eq!(old_unread.preview, "Historical preview text");
        assert!(old_star.is_starred);
        assert_eq!(
            f.service
                .lock()
                .unwrap()
                .mail_folders(&f.token.account_id)
                .unwrap()[0]
                .unread_count,
            1
        );

        // Round 3: both old messages are read/unstarred remotely -> converge locally.
        phase.store(3, Ordering::SeqCst);
        let outcome = sync_once(
            &f.shared,
            &f.token,
            &mut last_refresh,
            &mut memory,
            Reconcile {
                all: true,
                inbox: false,
            },
            None,
            &HashSet::new(),
        )
        .await;
        assert!(matches!(outcome, Outcome::Synced));
        let listed = f
            .service
            .lock()
            .unwrap()
            .list_emails(
                &serde_json::from_value::<EmailListQuery>(json!({ "folderId": inbox_id })).unwrap(),
            )
            .unwrap()
            .items;
        assert!(
            listed
                .iter()
                .find(|m| m.subject == "Old Unread")
                .unwrap()
                .is_read
        );
        assert!(
            !listed
                .iter()
                .find(|m| m.subject == "Old Starred")
                .unwrap()
                .is_starred
        );
        assert_eq!(
            f.service
                .lock()
                .unwrap()
                .mail_folders(&f.token.account_id)
                .unwrap()[0]
                .unread_count,
            0
        );

        // Round 4: local pending "mark unread" writeback is preserved and prevents
        // caching the pre-writeback server count in FolderMemory.
        let recent_id = listed
            .iter()
            .find(|m| m.subject == "Recent read")
            .unwrap()
            .id
            .clone();
        f.service
            .lock()
            .unwrap()
            .set_message_flag(&recent_id, Flag::Seen, false)
            .unwrap();
        let outcome = sync_once(
            &f.shared,
            &f.token,
            &mut last_refresh,
            &mut memory,
            Reconcile {
                all: true,
                inbox: false,
            },
            None,
            &HashSet::new(),
        )
        .await;
        assert!(matches!(outcome, Outcome::Synced));
        let recent = f
            .service
            .lock()
            .unwrap()
            .get_email(&recent_id)
            .unwrap()
            .summary;
        assert!(!recent.is_read);
        assert!(recent.pending_changes);
        assert_eq!(
            f.service
                .lock()
                .unwrap()
                .mail_folders(&f.token.account_id)
                .unwrap()[0]
                .unread_count,
            1
        );
        assert!(
            memory.take_remote_counts(&inbox_id).is_none(),
            "pending unread writeback must not poison FolderMemory with pre-writeback counts"
        );
    }
    fn cached_graph_fixture() -> (tempfile::TempDir, AccountService, SyncTarget) {
        let dir = tempfile::TempDir::new().unwrap();
        let mut s = AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let acc = create_test_graph_account(
            &mut s,
            &url::Url::parse("http://127.0.0.1:51718/v1.0").unwrap(),
        );
        let f = GraphFolder {
            id: "inbox".into(),
            parent_id: None,
            name: "Inbox".into(),
            role: FolderRole::Inbox,
            unread: 1,
            total: 1,
        };
        s.store_folders(&acc.id, &acc.mailbox_source_id, &folder_records(&[f]))
            .unwrap();
        let t = SyncTarget {
            account_id: acc.id.clone(),
            mailbox_source_id: acc.mailbox_source_id.clone(),
            folder_id: s.mail_folders(&acc.id).unwrap()[0].id.clone(),
            uid_validity: 1,
        };
        (dir, s, t)
    }

    fn store_cached_delta(
        s: &mut AccountService,
        t: &SyncTarget,
        now: chrono::DateTime<Utc>,
        changed: bool,
        received_at: Option<chrono::DateTime<Utc>>,
    ) -> bool {
        let m = GraphMessage {
            id: "same".into(),
            change_key: None,
            subject: if changed { "new".into() } else { "old".into() },
            body_preview: String::new(),
            from: None,
            to: vec![],
            cc: vec![],
            received_at,
            sent_at: None,
            is_read: Some(false),
            is_flagged: Some(false),
            is_draft: Some(false),
            has_attachments: Some(changed),
            internet_message_id: Some("<same@example.test>".into()),
            in_reply_to: None,
            references: vec![],
            list_unsubscribe: None,
            list_unsubscribe_post: None,
        };
        let cursor = s.ensure_generation(t, "2026-10-17").unwrap().unwrap();
        store_delta(
            s,
            t,
            &cursor,
            &DeltaOutcome {
                upserted: vec![m],
                ..Default::default()
            },
            &Supplement::default(),
            &GraphFolderCursor::default(),
            false,
            None,
            now,
        )
        .unwrap()
        .0
        .changed
    }

    #[test]
    fn graph_cached_item_can_supply_a_missing_date_without_changing_list_order() {
        let (_dir, mut s, t) = cached_graph_fixture();
        let now = Utc::now();
        s.storage_mut().managed_mail_storage = true;
        store_cached_delta(&mut s, &t, now, false, None);
        let read = |s: &AccountService| {
            s.storage().db.query_row("SELECT m.received_at,d.original_at FROM messages m LEFT JOIN message_original_dates d ON d.message_id=m.id",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?))).unwrap()
        };
        let original = read(&s);
        assert!(original.1.is_none());
        store_cached_delta(
            &mut s,
            &t,
            now,
            false,
            Some(now - chrono::Duration::days(3)),
        );
        let expected =
            (now - chrono::Duration::days(3)).to_rfc3339_opts(SecondsFormat::Millis, true);
        assert_eq!(read(&s), (original.0, Some(expected)));
    }
    #[test]
    fn graph_changed_metadata_without_a_change_key_retires_old_bytes() {
        let (_dir, mut s, t) = cached_graph_fixture();
        let now = Utc::now();
        let store =
            |s: &mut AccountService, changed| store_cached_delta(s, &t, now, changed, Some(now));
        store(&mut s, false);
        let id = s
            .list_emails(&EmailListQuery::default())
            .unwrap()
            .items
            .remove(0)
            .id;
        let before = s.body_identity(&id).unwrap();
        let raw = b"Subject: old\r\n\r\nold bytes";
        let blob = s.body_blobs().put(raw).unwrap();
        let rendered = crate::mail::render::render_stored(raw, &id, false).unwrap();
        assert!(s.body_begin(&before).unwrap());
        assert!(s.body_commit(&before, &blob, &rendered).unwrap());
        assert!(s.offline_mark_pinned(&id).unwrap());
        store(&mut s, false);
        assert!(s.body_current(&before).unwrap());
        let changed = store(&mut s, true);
        let current = s.body_current(&before).unwrap();
        let export = s.export_message_blob(&id).is_ok();
        let source = s.storage().prepare_local_source(before).is_ok();
        assert!(changed && !current && !export && !source);
        let updated = s.body_identity(&id).unwrap();
        assert!(updated.has_attachment);
        store(&mut s, true);
        assert!(s.body_current(&updated).unwrap());
    }
}
