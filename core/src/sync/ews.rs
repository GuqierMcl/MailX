//! EWS metadata sync uses the same worker, local cache, and revision events as IMAP.
//! Bodies remain on demand; a capped enumeration never proves a disappearance.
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
        sync_plan::{EwsPlan, PlanError},
    },
    ews::{EwsClient, EwsError, EwsFolder, EwsFolderRole, EwsItem, EwsItemFilter},
    imap::ImapError,
    mail::FolderRole,
    storage::{
        ews::{EwsItem as RemoteItem, UID_VALIDITY},
        messages::{FolderSyncCursor, SyncTarget},
    },
};

const WINDOW_DAYS: i64 = 30;
const WINDOW_LIMIT: usize = 1_000;
const PAGE_SIZE: usize = 200;
// Allow smaller server pages without allowing a broken cursor to make an
// unlimited number of requests in one polling round.
const MAX_PAGES: usize = 20;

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
    let plan = with_store(shared, token, move |service| Ok(service.ews_plan(&id))).await?;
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
    let mut client = EwsClient::connect(&plan.route, &plan.endpoint, &plan.user, &plan.password)
        .await
        .map_err(error)?;
    let do_list = fast_folder_ids.is_none() || manager::folders_due(*last_folder_refresh);
    let (mut all_targets, mut preserved, mut listed, mut counts) = if do_list {
        list_and_store_folders(
            shared,
            token,
            &mut client,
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
        if !probe_targets.is_empty() {
            let remote_ids: Vec<&str> = probe_targets
                .iter()
                .map(|(_, remote)| remote.as_str())
                .collect();
            match client.folder_counts(&remote_ids).await {
                Ok(fetched) => counts = fetched,
                Err(EwsError::NotFound) => {
                    // A target folder disappeared or was renamed remotely; fall
                    // back to a full directory listing in this same round so
                    // deleted folders are pruned without failing the round.
                    let (fresh_targets, fresh_preserved, fresh_listed, fresh_counts) =
                        list_and_store_folders(
                            shared,
                            token,
                            &mut client,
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
                Err(err) => return Err(error(err).into()),
            }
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
            &mut client,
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
            Err(error) => {
                if matches!(error, SyncError::Imap(ImapError::Rejected)) {
                    *last_folder_refresh = None;
                }
                let unusable = match &error {
                    SyncError::Imap(error) => !error.session_usable(),
                    _ => true,
                };
                let outcome = manager::from_sync_error(error);
                let next = match outcome {
                    Outcome::Transient(failure) | Outcome::Partial(failure) => failure,
                    Outcome::Blocked(failure) => {
                        shared.folder_update(token, &folder_id, |folder| {
                            folder.phase = manager::FolderSyncPhase::Failed;
                            folder.failure = Some(failure.clone());
                            folder.failure_since.get_or_insert_with(|| {
                                chrono::Utc::now()
                                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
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
                if unusable {
                    return Ok(Outcome::Transient(next));
                }
                failure.get_or_insert(next);
            }
        }
    }
    super::move_checks::Reader::Ews(&mut client)
        .run(shared, token)
        .await?;
    Ok(failure.map_or(Outcome::Synced, Outcome::Partial))
}

#[allow(clippy::type_complexity)]
async fn list_and_store_folders(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    client: &mut EwsClient,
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
    let folders = client.folders().await.map_err(error)?;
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

#[allow(clippy::too_many_arguments)]
async fn sync_folder(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    client: &mut EwsClient,
    folder_id: &str,
    remote_name: &str,
    counts: Option<(u32, u32)>,
    memory: &mut FolderMemory,
    reconcile: Reconcile,
    round: &mut FolderRound,
) -> Result<(), SyncError> {
    let started = Instant::now();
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
    let (cursor, role, scheduled, observation) = with_store(shared, token, move |service| {
        let Some(cursor) = service.ensure_generation(&guard, &initial_since)? else {
            return Ok((None, None, false, Default::default()));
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
                scheduled =
                    service.schedule_account_backfill(&account_id_for_window, effective, today)?;
            }
        }
        let observation = crate::storage::backup::cleanup::evidence::Observation::begin(
            service.storage(),
            &guard,
            now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        )?;
        Ok((Some(cursor), role, scheduled, observation))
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
    let (window_items, capped) = enumerate(client, remote_name, since).await?;

    let can_reuse = match (previous, counts) {
        (Some(prev), Some((server_unread, server_total))) => {
            !cursor.created
                && prev.server_unread == server_unread
                && prev.server_total == server_total
                && started.duration_since(prev.reconciled_at) < FULL_RECONCILE_INTERVAL
        }
        _ => false,
    };

    let mut unseen_items: Vec<EwsItem> = Vec::new();
    let mut unseen_complete = false;
    let mut flagged_items: Vec<EwsItem> = Vec::new();
    let mut flagged_complete = false;

    let (effective_counts, reconciled_at) = if can_reuse {
        let prev = previous.expect("can_reuse requires previous snapshot");
        let total = counts.map(|(_, total)| total).unwrap_or(prev.server_total);
        (Some((prev.effective_unseen, total)), prev.reconciled_at)
    } else {
        let effective_counts = if let Some((server_unread, server_total)) = counts {
            let window_has_unread = window_items.iter().any(|item| !item.is_read);
            let effective_unseen = if pulls_historical_unseen(role) {
                if (server_unread == 0 && !window_has_unread)
                    || (server_total == 0 && window_items.is_empty())
                {
                    unseen_complete = true;
                    0
                } else {
                    match enumerate_filtered(
                        client,
                        remote_name,
                        EwsItemFilter::Unread,
                        UNSEEN_WINDOW_LIMIT,
                    )
                    .await?
                    {
                        Some((found, false)) => {
                            let exact = u32::try_from(found.len()).unwrap_or(server_unread);
                            unseen_items = found;
                            unseen_complete = true;
                            exact
                        }
                        Some((found, true)) => {
                            let fetched_len = u32::try_from(found.len()).unwrap_or(u32::MAX);
                            unseen_items = found;
                            unseen_complete = false;
                            server_unread.max(fetched_len)
                        }
                        None => server_unread,
                    }
                }
            } else {
                server_unread
            };

            if pulls_historical_flagged(role) {
                if server_total == 0 && window_items.is_empty() {
                    flagged_complete = true;
                } else if let Some((found, found_capped)) = enumerate_filtered(
                    client,
                    remote_name,
                    EwsItemFilter::Flagged,
                    FLAGGED_WINDOW_LIMIT,
                )
                .await?
                {
                    flagged_complete = !found_capped;
                    flagged_items = found;
                }
            }
            Some((effective_unseen, server_total))
        } else {
            None
        };
        (effective_counts, started)
    };

    let hot_ids: HashSet<String> = window_items.iter().map(|item| item.id.clone()).collect();
    let unseen_remote_ids: HashSet<String> =
        unseen_items.iter().map(|item| item.id.clone()).collect();
    let flagged_remote_ids: HashSet<String> =
        flagged_items.iter().map(|item| item.id.clone()).collect();

    let mut items =
        Vec::with_capacity(window_items.len() + unseen_items.len() + flagged_items.len());
    let mut seen_ids = HashSet::new();
    for item in window_items
        .into_iter()
        .chain(unseen_items)
        .chain(flagged_items)
    {
        if seen_ids.insert(item.id.clone()) {
            items.push(item);
        }
    }

    // Polling never rewrites the headers of a message already cached, so only
    // items without a present local copy need the extra recipient GetItem.
    // Read/flag state still comes from every FindItem summary.
    let guard = target.clone();
    let ids: Vec<_> = items.iter().map(|item| item.id.clone()).collect();
    let cached = with_store(shared, token, move |service| {
        let ids: Vec<_> = ids.iter().map(String::as_str).collect();
        service.ews_cached_items(&guard, &ids)
    })
    .await?;
    let mut fetch: Vec<_> = items
        .iter()
        .filter(|item| !cached.contains(&item.id))
        .cloned()
        .collect();
    client.recipients(&mut fetch).await.map_err(error)?;
    let mut fetched: HashMap<_, _> = fetch
        .into_iter()
        .map(|item| (item.id.clone(), item))
        .collect();
    for item in &mut items {
        if let Some(full) = fetched.remove(&item.id) {
            *item = full;
        }
    }
    let guard = target.clone();
    let (stored, waiting_unread) = with_store(shared, token, move |service| {
        let snapshot = Snapshot {
            items,
            hot_ids,
            unseen_remote_ids,
            unseen_complete,
            flagged_remote_ids,
            flagged_complete,
            capped,
            without_recipients: cached,
        };
        let result = store_snapshot(service, &guard, &cursor, &snapshot, effective_counts, now)?;
        if !snapshot.capped {
            observation.finish_list(
                service.storage(),
                &guard,
                snapshot
                    .items
                    .iter()
                    .filter(|item| snapshot.hot_ids.contains(&item.id))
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

async fn enumerate(
    client: &mut EwsClient,
    folder: &str,
    since: DateTime<Utc>,
) -> Result<(Vec<EwsItem>, bool), SyncError> {
    let mut items = Vec::new();
    let mut ids = HashSet::new();
    let mut offset = 0;
    let mut scanned = 0;
    let mut pages = 0;
    loop {
        let page = client
            .items(folder, since, offset, PAGE_SIZE.min(WINDOW_LIMIT - scanned))
            .await
            .map_err(error)?;
        pages += 1;
        // Non-mail items (posts, appointments) occupy page slots but are
        // omitted from `items`; only a page with no elements at all is empty.
        if page.scanned == 0 && page.next_offset.is_some() {
            return Err(
                ImapError::Protocol("Exchange returned an empty nonterminal page".into()).into(),
            );
        }
        scanned += page.scanned;
        for item in page.items {
            if ids.insert(item.id.clone()) {
                items.push(item);
            }
        }
        let Some(next) = page.next_offset else {
            return Ok((items, false));
        };
        if next <= offset {
            return Err(ImapError::Protocol("Exchange paging did not advance".into()).into());
        }
        if scanned >= WINDOW_LIMIT || pages >= MAX_PAGES {
            return Ok((items, true));
        }
        offset = next;
    }
}

async fn enumerate_filtered(
    client: &mut EwsClient,
    folder: &str,
    filter: EwsItemFilter,
    limit: usize,
) -> Result<Option<(Vec<EwsItem>, bool)>, SyncError> {
    if limit == 0 {
        return Ok(Some((Vec::new(), false)));
    }
    let mut items = Vec::new();
    let mut ids = HashSet::new();
    let mut offset = 0;
    let mut scanned = 0;
    let mut pages = 0;
    loop {
        let page = match client
            .items_filtered(folder, filter, offset, PAGE_SIZE)
            .await
        {
            Ok(page) => page,
            // Servers that reject a filter restriction on page 1 (e.g. extended
            // property filter) degrade gracefully and continue syncing the
            // ordinary window. Transient availability / folder-gone errors and
            // errors on subsequent pages still propagate.
            Err(EwsError::Server { code })
                if offset == 0
                    && matches!(
                        code.as_str(),
                        "ErrorUnsupportedPathForQuery"
                            | "ErrorInvalidRestriction"
                            | "ErrorInvalidExtendedProperty"
                            | "ErrorInvalidPropertyRequest"
                            | "ErrorInvalidPropertyForOperation"
                            | "ErrorInvalidRequest"
                            | "ErrorSchemaValidation"
                            | "ErrorInvalidFolderTypeForOperation"
                    ) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(error(err).into()),
        };
        pages += 1;
        if page.scanned == 0 && page.next_offset.is_some() {
            return Err(
                ImapError::Protocol("Exchange returned an empty nonterminal page".into()).into(),
            );
        }
        scanned += page.scanned;
        let mut overflowed = false;
        for item in page.items {
            if !ids.insert(item.id.clone()) {
                continue;
            }
            if items.len() >= limit {
                overflowed = true;
                break;
            }
            items.push(item);
        }
        if overflowed {
            return Ok(Some((items, true)));
        }
        let Some(next) = page.next_offset else {
            return Ok(Some((items, false)));
        };
        if next <= offset {
            return Err(ImapError::Protocol("Exchange paging did not advance".into()).into());
        }
        if items.len() >= limit || scanned >= WINDOW_LIMIT || pages >= MAX_PAGES {
            return Ok(Some((items, true)));
        }
        offset = next;
    }
}

/// One folder enumeration ready to commit.
struct Snapshot {
    items: Vec<EwsItem>,
    /// Remote item ids from the hot date window (eligible for incoming rules
    /// and new-mail notifications; out-of-window supplements are excluded).
    hot_ids: HashSet<String>,
    unseen_remote_ids: HashSet<String>,
    unseen_complete: bool,
    flagged_remote_ids: HashSet<String>,
    flagged_complete: bool,
    /// The newest-first listing hit its budget; it proves no disappearance.
    capped: bool,
    /// Items whose recipients were not loaded because they looked cached.
    without_recipients: HashSet<String>,
}

fn store_snapshot(
    service: &mut AccountService,
    target: &SyncTarget,
    cursor: &FolderSyncCursor,
    snapshot: &Snapshot,
    counts: Option<(u32, u32)>,
    now: DateTime<Utc>,
) -> Result<(FolderRound, bool), AppError> {
    let Snapshot {
        items,
        hot_ids,
        unseen_remote_ids,
        unseen_complete,
        flagged_remote_ids,
        flagged_complete,
        capped,
        without_recipients,
    } = snapshot;
    let capped = *capped;
    let unseen_complete = *unseen_complete;
    let flagged_complete = *flagged_complete;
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
    let previous_highest =
        service.folder_seq_highest_uid(&target.folder_id, crate::mail::PROXY_GENERATION)?;
    let assigned = service
        .ews_observed(target, items.iter().map(observation))?
        .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
    round.changed |= assigned.iter().any(|item| item.version_changed);
    // Only a complete enumeration proves a remote item disappeared. The
    // capped newest page says nothing about cached messages beyond it.
    let mut deleted_uids: HashSet<u32> = HashSet::new();
    if !capped {
        let remote: HashSet<_> = items.iter().map(|item| item.id.as_str()).collect();
        let mut deleted = Vec::new();
        for cached_item in &cached {
            if cached_item.received_at.as_str() >= cursor.window_start.as_str()
                && let Some(item) = service.ews_item(target, cached_item.uid)?
                && !remote.contains(item.item_id.as_str())
            {
                deleted.push(cached_item.uid);
            }
        }
        deleted_uids.extend(deleted.iter().copied());
        round.changed |= checked(service.mark_deleted(target, &deleted)?)? > 0;
    }
    let hot_assigned_uids: HashSet<u32> = items
        .iter()
        .zip(&assigned)
        .filter(|(item, _)| hot_ids.contains(&item.id))
        .map(|(_, mapped)| mapped.uid)
        .collect();
    let new: Vec<_> = items
        .iter()
        .zip(&assigned)
        .filter(|(_, assigned)| !cached_ids.contains(&assigned.uid))
        // Recipients were skipped because the item looked cached. If its local
        // copy vanished meanwhile, wait for the next round's full metadata.
        .filter(|(item, _)| !without_recipients.contains(&item.id))
        .map(|(item, assigned)| message_record(assigned.uid, item, now))
        .collect();
    let mut flags: Vec<(u32, Vec<String>)> = items
        .iter()
        .zip(&assigned)
        .map(|(item, assigned)| (assigned.uid, flags(item)))
        .collect();
    if unseen_complete || flagged_complete {
        let updated_uids: HashSet<u32> = flags.iter().map(|(uid, _)| *uid).collect();
        for cached_item in &cached {
            if deleted_uids.contains(&cached_item.uid) || updated_uids.contains(&cached_item.uid) {
                continue;
            }
            let check_unseen = unseen_complete && !cached_item.is_read;
            let check_flagged = flagged_complete && cached_item.is_flagged;
            if !check_unseen && !check_flagged {
                continue;
            }
            let Some(remote_item) = service.ews_item(target, cached_item.uid)? else {
                continue;
            };
            let next_read = if check_unseen && !unseen_remote_ids.contains(&remote_item.item_id) {
                true
            } else {
                cached_item.is_read
            };
            let next_flagged =
                if check_flagged && !flagged_remote_ids.contains(&remote_item.item_id) {
                    false
                } else {
                    cached_item.is_flagged
                };
            if (next_read, next_flagged) != (cached_item.is_read, cached_item.is_flagged) {
                flags.push((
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
    checked(service.begin_backfill(target, capped)?)?;
    // Existing messages are refreshed through apply_flags, which preserves a
    // local pending change; store_message_batch is for new/revived records.
    if !new.is_empty() {
        round.changed |= checked(service.store_message_batch(target, &new, highest)?)? > 0;
    }
    round.changed |= checked(service.apply_flags(target, &flags)?)? > 0;
    let mut previews = HashMap::new();
    for (item, mapped) in items.iter().zip(&assigned) {
        if let Some(preview) = item.preview.as_deref()
            && let Some(id) = service.ews_message_id(target, mapped.uid)?
        {
            previews.insert(id, crate::mail::render::preview(Some(preview)));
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
    round.changed |= !cursor.backfill_done || cursor.window_capped != capped;
    round.changed |= checked(service.reconcile_sent_folder(
        &target.account_id,
        &target.mailbox_source_id,
        &target.folder_id,
    )?)? > 0;
    let comparable = !cursor.created && (cursor.backfill_done || previous_highest > 0);
    let is_newer =
        |item: &MessageRecord| item.uid > previous_highest && hot_assigned_uids.contains(&item.uid);
    let arrival_since = (now - Duration::hours(24)).to_rfc3339_opts(SecondsFormat::Millis, true);
    round.stored = StoredMail::count(&new, comparable.then_some(&is_newer), &arrival_since);
    if comparable {
        let arrived: Vec<_> = new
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

pub(super) fn flags(item: &EwsItem) -> Vec<String> {
    let mut flags = Vec::new();
    if item.is_read {
        flags.push("\\Seen".into());
    }
    if item.is_flagged {
        flags.push("\\Flagged".into());
    }
    if item.is_replied {
        flags.push("\\Answered".into());
    }
    if item.is_forwarded {
        flags.push("$Forwarded".into());
    }
    flags
}

fn identifier(value: &str) -> Option<String> {
    let value = value.trim().trim_start_matches('<').trim_end_matches('>');
    (!value.is_empty() && value.len() <= 998 && !value.chars().any(char::is_whitespace))
        .then(|| value.to_owned())
}

pub(super) fn observation(
    item: &EwsItem,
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
            preview: item.preview.as_deref().filter(|v| !v.is_empty()),
            size: u32::try_from(item.size).ok().filter(|n| *n > 0),
            attachments: item.has_attachments,
        },
    )
}

pub(super) fn message_record(uid: u32, item: &EwsItem, now: DateTime<Utc>) -> MessageRecord {
    let from_name = item.from.as_ref().and_then(|from| from.name.clone());
    let from_address = item
        .from
        .as_ref()
        .map(|from| from.address.clone())
        .unwrap_or_default();
    let in_reply_to = item.in_reply_to.as_deref().and_then(identifier);
    let (detected_category, is_code_candidate) =
        crate::mail::category::classify_message(crate::mail::category::ClassificationInput {
            from_address: &from_address,
            from_name: from_name.as_deref(),
            subject: &item.subject,
            in_reply_to_present: in_reply_to.is_some(),
            ..Default::default()
        });
    MessageRecord {
        uid,
        message_id_header: item.internet_message_id.as_deref().and_then(identifier),
        original_message_id: None,
        provider_identity: None,
        server_received_at: item.received_at.is_some(),
        sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
        in_reply_to,
        references_header: item
            .references
            .as_deref()
            .map(|value| {
                value
                    .split_whitespace()
                    .filter_map(identifier)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|value| !value.is_empty()),
        subject: item.subject.clone(),
        from_name,
        from_address,
        to_addresses: item.to.clone(),
        cc_addresses: item.cc.clone(),
        reply_to_addresses: item.reply_to.clone(),
        received_at: item
            .received_at
            .unwrap_or(now)
            .to_rfc3339_opts(SecondsFormat::Millis, true),
        sent_at: item
            .sent_at
            .map(|sent| sent.to_rfc3339_opts(SecondsFormat::Millis, true)),
        size: u32::try_from(item.size).ok(),
        is_read: item.is_read,
        is_flagged: item.is_flagged,
        flags: flags(item),
        has_attachment: item.has_attachments.unwrap_or_default(),
        detected_category,
        is_code_candidate,
        list_unsubscribe: None,
    }
}

fn folder_records(folders: &[EwsFolder]) -> Vec<FolderRecord> {
    let archive_root = crate::ews::primary_inbox(folders).map(|(_, root)| root);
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
            role: match folder.role {
                Some(EwsFolderRole::Inbox) => FolderRole::Inbox,
                Some(EwsFolderRole::Sent) => FolderRole::Sent,
                Some(EwsFolderRole::Drafts) => FolderRole::Drafts,
                Some(EwsFolderRole::Deleted) => FolderRole::Trash,
                Some(EwsFolderRole::Junk) => FolderRole::Junk,
                Some(EwsFolderRole::Archive)
                    if archive_root.is_some() && folder.parent_id.as_deref() == archive_root =>
                {
                    FolderRole::Archive
                }
                Some(EwsFolderRole::Archive) | None => FolderRole::Other,
            },
            selectable: true,
            attributes: Vec::new(),
            status: None,
        })
        .collect()
}

pub(crate) fn error(error: EwsError) -> ImapError {
    match error {
        EwsError::Net(error) => ImapError::Net(error),
        EwsError::Timeout => ImapError::Timeout,
        EwsError::Authentication => {
            ImapError::Authentication("Exchange refused the sign-in".into())
        }
        EwsError::AuthUnsupported => {
            ImapError::Unsupported("Exchange requires a supported NTLM sign-in".into())
        }
        EwsError::TooLarge => ImapError::TooLarge,
        EwsError::NotFound => ImapError::Mailbox("Exchange item no longer exists".into()),
        EwsError::Server { .. } => ImapError::Mailbox("Exchange rejected the request".into()),
        _ => ImapError::Protocol("Exchange request failed".into()),
    }
}

pub(crate) async fn fetch_mime(
    plan: &EwsPlan,
    item: &RemoteItem,
    limit: usize,
) -> Result<Option<Vec<u8>>, ImapError> {
    fetch_mime_bounded(
        plan,
        item,
        limit,
        None,
        &mut crate::mail::MimeAttempt::default(),
    )
    .await
}

pub(crate) async fn fetch_mime_bounded(
    plan: &EwsPlan,
    item: &RemoteItem,
    limit: usize,
    timeouts: Option<(std::time::Duration, std::time::Duration)>,
    attempt: &mut crate::mail::MimeAttempt,
) -> Result<Option<Vec<u8>>, ImapError> {
    let connect = EwsClient::connect(&plan.route, &plan.endpoint, &plan.user, &plan.password);
    let mut client = match timeouts {
        Some((connect_timeout, _)) => tokio::time::timeout(connect_timeout, connect)
            .await
            .map_err(|_| ImapError::Timeout)?
            .map_err(error)?,
        None => connect.await.map_err(error)?,
    };
    let mime = client.mime(&item.item_id, item.change_key.as_deref(), limit, attempt);
    let fetched = match timeouts {
        Some((_, fetch_timeout)) => tokio::time::timeout(fetch_timeout, mime)
            .await
            .map_err(|_| ImapError::Timeout)?,
        None => mime.await,
    };
    match fetched {
        Ok(raw) => Ok(Some(raw)),
        Err(EwsError::NotFound) => Ok(None),
        Err(failure) => Err(error(failure)),
    }
}

#[cfg(test)]
pub(crate) mod tests;
