//! Microsoft Graph metadata & delta sync sharing MailX's worker, local cache,
//! backfill queue, and revision events. Bodies remain on demand via `$value`.
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use chrono::{DateTime, Duration, NaiveDate, SecondsFormat, Utc};
use tokio::time::Instant;

use super::{
    folders::FolderRecord,
    headers::MessageRecord,
    manager::{self, Outcome, Shared, SyncError, WorkerToken, with_store},
    messages::FolderRound,
};
use crate::{
    AppError, ErrorCode,
    accounts::{
        AccountService,
        sync_plan::{GraphPlan, PlanError},
    },
    graph::{DeltaOutcome, GraphClient, GraphError, GraphFolder, GraphMessage, GraphRecipient},
    imap::ImapError,
    mail::MailAddress,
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
    fast_folder_ids: Option<&HashSet<String>>,
    requested_folders: &HashSet<String>,
) -> Outcome {
    match round(
        shared,
        token,
        last_folder_refresh,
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
    fast_folder_ids: Option<&HashSet<String>>,
    requested_folders: &HashSet<String>,
) -> Result<Outcome, SyncError> {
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
            &mut round,
        )
        .await;
        shared.emit_rule_effects(&round.rule_effects);
        shared.announce(token, round.arrivals).await;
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
    let account = token.account_id.clone();
    let source = token.source.clone();
    let requested = requested_folders.clone();
    let (targets, preserved, listed) = with_store(shared, token, move |service| {
        let shape = |folders: Vec<crate::mail::Folder>| {
            let mut shape: Vec<_> = folders
                .into_iter()
                .map(|folder| {
                    (
                        folder.id,
                        folder.parent_id,
                        folder.name,
                        folder.role,
                        folder.selectable,
                    )
                })
                .collect();
            shape.sort_by(|a, b| a.0.cmp(&b.0));
            shape
        };
        let before = shape(service.mail_folders(&account)?);
        if !service.store_folders(&account, &source, &records)? {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let listed = before != shape(service.mail_folders(&account)?);
        Ok((
            service.sync_folders_with_requested(&account, &source, &requested)?,
            service.on_demand_mirror_folder_ids(&account, &source)?,
            listed,
        ))
    })
    .await?;
    *last_folder_refresh = Some(Instant::now());
    let counts: HashMap<_, _> = folders
        .into_iter()
        .map(|folder| (folder.id, (folder.unread, folder.total)))
        .collect();
    Ok((targets, preserved, listed, counts))
}

async fn sync_folder(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    client: &GraphClient,
    folder_id: &str,
    remote_name: &str,
    counts: Option<(u32, u32)>,
    round: &mut FolderRound,
) -> Result<(), SyncError> {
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
    let (cursor, graph_cursor, scheduled) = with_store(shared, token, move |service| {
        let Some(cursor) = service.ensure_generation(&guard, &initial_since)? else {
            return Ok((None, None, false));
        };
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
        let graph_cursor = service.graph_folder_cursor(&guard)?;
        Ok((Some(cursor), graph_cursor, scheduled))
    })
    .await?;
    let cursor = cursor.ok_or(SyncError::Stale)?;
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

    let full_window_reconcile = (resume_link.is_none() || reset_performed)
        && delta.delta_link.is_some()
        && delta.next_link.is_none();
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
    let stored = with_store(shared, token, move |service| {
        store_delta(
            service,
            &guard,
            &cursor,
            &delta,
            &next_cursor,
            full_window_reconcile,
            counts,
            now,
        )
    })
    .await?;
    round.changed = stored.changed;
    round.arrivals = stored.arrivals;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn store_delta(
    service: &mut AccountService,
    target: &SyncTarget,
    cursor: &FolderSyncCursor,
    delta: &DeltaOutcome,
    next_cursor: &GraphFolderCursor,
    full_window_reconcile: bool,
    counts: Option<(u32, u32)>,
    now: DateTime<Utc>,
) -> Result<FolderRound, AppError> {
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
    let cached_flags: HashMap<u32, (bool, bool, bool)> = cached
        .iter()
        .map(|item| (item.uid, (item.is_read, item.is_flagged, item.is_draft)))
        .collect();
    let previous_highest =
        service.folder_seq_highest_uid(&target.folder_id, crate::mail::PROXY_GENERATION)?;

    // Process explicit `@removed` delta tombstones first.
    if !delta.removed_ids.is_empty() {
        let removed_uids = service.graph_uids_for_remote_ids(target, &delta.removed_ids)?;
        if !removed_uids.is_empty() {
            round.changed |= checked(service.mark_deleted(target, &removed_uids)?)? > 0;
        }
    }

    let keys: Vec<_> = delta
        .upserted
        .iter()
        .map(|item| (item.id.clone(), item.change_key.clone()))
        .collect();
    let assigned = service
        .graph_assign(target, &keys)?
        .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;

    // If this round completed a full windowed enumeration (initial sync or post-410 reset),
    // reconcile any locally cached messages in the active window that disappeared remotely.
    if full_window_reconcile {
        let remote: HashSet<_> = delta.upserted.iter().map(|item| item.id.as_str()).collect();
        let mut deleted = Vec::new();
        for cached_item in &cached {
            if cached_item.received_at.as_str() >= cursor.window_start.as_str()
                && let Some(item) = service.graph_item(target, cached_item.uid)?
                && !remote.contains(item.item_id.as_str())
            {
                deleted.push(cached_item.uid);
            }
        }
        if !deleted.is_empty() {
            round.changed |= checked(service.mark_deleted(target, &deleted)?)? > 0;
        }
    }

    let new_records: Vec<_> = delta
        .upserted
        .iter()
        .zip(&assigned)
        .filter(|(_, assigned)| !cached_ids.contains(&assigned.uid))
        .map(|(item, assigned)| message_record(assigned.uid, item, now))
        .collect();

    let flags_updates: Vec<_> = delta
        .upserted
        .iter()
        .zip(&assigned)
        .filter(|(item, _)| {
            item.is_read.is_some() || item.is_flagged.is_some() || item.is_draft.is_some()
        })
        .map(|(item, assigned)| {
            let baseline = cached_flags
                .get(&assigned.uid)
                .copied()
                .unwrap_or((false, false, false));
            (assigned.uid, merged_flags(item, baseline))
        })
        .collect();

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
    for (item, mapped) in delta.upserted.iter().zip(&assigned) {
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

    if !cursor.created && cursor.backfill_done {
        let arrived: Vec<_> = new_records
            .iter()
            .filter(|item| item.uid > previous_highest)
            .map(|item| item.uid)
            .collect();
        if !arrived.is_empty() {
            let rule_effects = service.apply_incoming_rules_to_uids(target, &arrived, now);
            let mut arrivals = service.new_arrivals(
                target,
                &arrived,
                &(now - Duration::hours(24)).to_rfc3339_opts(SecondsFormat::Millis, true),
            )?;
            if !rule_effects.suppress_notification_ids.is_empty() {
                arrivals.retain(|item| {
                    !rule_effects
                        .suppress_notification_ids
                        .contains(&item.email_id)
                });
            }
            round.changed |= rule_effects.affected.changed_count > 0;
            round.rule_effects = rule_effects;
            round.arrivals = arrivals;
        }
    }
    Ok(round)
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
        name: recipient.name.clone(),
        address: recipient.address.clone(),
    }
}

pub(super) fn message_record(uid: u32, item: &GraphMessage, now: DateTime<Utc>) -> MessageRecord {
    let from_name = item.from.as_ref().and_then(|from| from.name.clone());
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
    fetch_mime_bounded(plan, item, limit, None, &mut KeptConnection::default()).await
}

pub(crate) async fn fetch_mime_bounded(
    plan: &GraphPlan,
    item: &GraphItemRecord,
    limit: usize,
    timeouts: Option<(std::time::Duration, std::time::Duration)>,
    kept: &mut KeptConnection,
) -> Result<Option<Vec<u8>>, ImapError> {
    let client = GraphClient::from_plan(plan);
    let fut = client.fetch_mime(&item.item_id, limit, kept);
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
