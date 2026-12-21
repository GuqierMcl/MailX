//! Microsoft Graph executes MailX's shared flag, move, and deletion queues.
use chrono::{Duration, Utc};

use super::*;
use crate::{
    accounts::sync_plan::GraphPlan,
    graph::{GraphClient, GraphError},
    storage::{
        graph::{GraphItemRecord, UID_VALIDITY},
        messages::SyncTarget,
        moves::{MoveLanding, PendingMove},
    },
};

pub(super) async fn run(
    service: &Arc<Mutex<AccountService>>,
    account: &str,
    plan: GraphPlan,
    changes: Vec<PendingChange>,
    moves: Vec<PendingMove>,
    deletions: Vec<PendingDeletion>,
    mut report: WriteBackReport,
) -> RoundEnd {
    let client = GraphClient::from_plan(&plan);
    let source = &plan.mailbox_source_id;
    let mut unsettled = changes.len() + moves.len() + deletions.len();

    // 1. Flag changes (`PATCH /me/messages/{id}`)
    let mut groups: BTreeMap<(String, u32), Vec<PendingChange>> = BTreeMap::new();
    for change in changes {
        groups
            .entry((change.folder_id.clone(), change.uid))
            .or_default()
            .push(change);
    }
    let mut finished_changes: Vec<PendingChange> = Vec::new();
    let mut retried_changes: Vec<PendingChange> = Vec::new();
    let flush_flags = |finished: &mut Vec<PendingChange>,
                       retried: &mut Vec<PendingChange>,
                       report: &mut WriteBackReport| {
        if !finished.is_empty() {
            if service.finish_many(finished).is_ok() {
                report.sent += finished.len();
            } else {
                report.waiting += finished.len();
            }
            finished.clear();
        }
        if !retried.is_empty() {
            let _ = service.retry_many(retried);
            report.waiting += retried.len();
            retried.clear();
        }
    };
    for (_, group) in groups {
        unsettled -= group.len();
        let first = &group[0];
        let target = SyncTarget {
            account_id: first.account_id.clone(),
            mailbox_source_id: first.mailbox_source_id.clone(),
            folder_id: first.folder_id.clone(),
            uid_validity: first.uid_validity,
        };
        let item = match lookup(service, target, first.uid).await {
            Ok(Some(item)) => item,
            _ => {
                retried_changes.extend(group);
                continue;
            }
        };
        let (basic_changes, response_changes): (Vec<_>, Vec<_>) = group
            .into_iter()
            .partition(|change| matches!(change.flag, Flag::Seen | Flag::Flagged));
        if !basic_changes.is_empty() {
            let read = basic_changes
                .iter()
                .find(|change| change.flag == Flag::Seen)
                .map(|change| change.wanted);
            let starred = basic_changes
                .iter()
                .find(|change| change.flag == Flag::Flagged)
                .map(|change| change.wanted);
            match client.set_flags(&item.item_id, read, starred).await {
                Ok(()) => finished_changes.extend(basic_changes),
                Err(GraphError::SignInRequired) => {
                    flush_flags(&mut finished_changes, &mut retried_changes, &mut report);
                    return RoundEnd::Blocked;
                }
                Err(GraphError::Authentication) => {
                    flush_flags(&mut finished_changes, &mut retried_changes, &mut report);
                    report.waiting += basic_changes.len() + response_changes.len() + unsettled;
                    return RoundEnd::OAuthRejected(report);
                }
                Err(GraphError::Forbidden) => {
                    flush_flags(&mut finished_changes, &mut retried_changes, &mut report);
                    return RoundEnd::ProviderPolicy;
                }
                Err(err) if err.is_unavailable() => {
                    flush_flags(&mut finished_changes, &mut retried_changes, &mut report);
                    report.waiting += basic_changes.len() + response_changes.len() + unsettled;
                    return stopped(service, account, report).await;
                }
                Err(_) => retried_changes.extend(basic_changes),
            }
        }
        if !response_changes.is_empty() {
            let want_answered = response_changes
                .iter()
                .any(|change| change.flag == Flag::Answered && change.wanted);
            let want_forwarded = response_changes
                .iter()
                .any(|change| change.flag == Flag::Forwarded && change.wanted);
            if !want_answered && !want_forwarded {
                finished_changes.extend(response_changes);
            } else {
                match client
                    .set_response_flags(&item.item_id, want_answered, want_forwarded)
                    .await
                {
                    Ok(()) => finished_changes.extend(response_changes),
                    Err(GraphError::SignInRequired) => {
                        flush_flags(&mut finished_changes, &mut retried_changes, &mut report);
                        return RoundEnd::Blocked;
                    }
                    Err(GraphError::Authentication) => {
                        flush_flags(&mut finished_changes, &mut retried_changes, &mut report);
                        report.waiting += response_changes.len() + unsettled;
                        return RoundEnd::OAuthRejected(report);
                    }
                    Err(err) if err.is_unavailable() => {
                        flush_flags(&mut finished_changes, &mut retried_changes, &mut report);
                        report.waiting += response_changes.len() + unsettled;
                        return stopped(service, account, report).await;
                    }
                    Err(
                        GraphError::BadRequest
                        | GraphError::Forbidden
                        | GraphError::NotFound
                        | GraphError::Protocol,
                    ) => {
                        // Tenant or consumer MSA rejected extended property writes; keep locally.
                        let _ = service.local_many(&response_changes);
                    }
                    Err(_) => retried_changes.extend(response_changes),
                }
            }
        }
    }
    flush_flags(&mut finished_changes, &mut retried_changes, &mut report);

    // 2. Server moves (`POST /me/messages/{id}/move`)
    for pending in moves {
        unsettled -= 1;
        let ids = vec![pending.message_id.clone()];
        let source_target = SyncTarget {
            account_id: account.to_owned(),
            mailbox_source_id: source.to_owned(),
            folder_id: pending.folder_id.clone(),
            uid_validity: pending.uid_validity,
        };
        let item = match lookup(service, source_target, pending.uid).await {
            Ok(Some(item)) => item,
            Ok(None) => {
                if let Ok(count) = MoveQueue::impossible(service.as_ref(), &ids) {
                    report.moves_given_back += count as usize;
                } else {
                    report.waiting += 1;
                }
                continue;
            }
            Err(_) => {
                report.waiting += 1;
                continue;
            }
        };
        let already_tried = pending.target_uid_validity.is_some() || pending.attempts > 0;
        if pending.target_uid_validity.is_none()
            && MoveQueue::note_target(service.as_ref(), &ids, UID_VALIDITY, None).is_err()
        {
            report.waiting += 1;
            continue;
        }
        match client
            .move_message(&item.item_id, &pending.target_remote_name)
            .await
        {
            Ok(moved) => {
                let target_sync = SyncTarget {
                    account_id: account.to_owned(),
                    mailbox_source_id: source.to_owned(),
                    folder_id: pending.target_folder_id.clone(),
                    uid_validity: UID_VALIDITY,
                };
                match assign_moved_uid(service, target_sync, moved.id, moved.change_key).await {
                    Ok(Some(new_uid)) => {
                        let landing = MoveLanding {
                            message_id: pending.message_id,
                            uid_validity: UID_VALIDITY,
                            uid: new_uid,
                        };
                        match MoveQueue::moved(service.as_ref(), &[landing], &[]) {
                            Ok(()) => report.moved += 1,
                            Err(_) => report.waiting += 1,
                        }
                    }
                    _ => match MoveQueue::moved(service.as_ref(), &[], &ids) {
                        Ok(()) => report.moved += 1,
                        Err(_) => report.waiting += 1,
                    },
                }
            }
            Err(GraphError::NotFound) if already_tried => {
                // Previous attempt likely succeeded before disconnect; tombstone source
                // and let destination delta sync pick up the moved copy cleanly.
                match MoveQueue::moved(service.as_ref(), &[], &ids) {
                    Ok(()) => report.moved += 1,
                    Err(_) => report.waiting += 1,
                }
            }
            Err(GraphError::NotFound) => {
                if let Ok(count) = MoveQueue::impossible(service.as_ref(), &ids) {
                    report.moves_given_back += count as usize;
                } else {
                    report.waiting += 1;
                }
            }
            Err(GraphError::SignInRequired) => return RoundEnd::Blocked,
            Err(GraphError::Authentication) => {
                report.waiting += 1 + unsettled;
                return RoundEnd::OAuthRejected(report);
            }
            Err(GraphError::Forbidden) => return RoundEnd::ProviderPolicy,
            Err(err) if err.is_unavailable() => {
                report.waiting += 1 + unsettled;
                return stopped(service, account, report).await;
            }
            Err(_) => {
                let given_back = MoveQueue::refused(service.as_ref(), &ids).unwrap_or(0) as usize;
                report.moves_given_back += given_back;
                report.waiting += 1usize.saturating_sub(given_back);
            }
        }
    }

    // 3. Deletions (soft-delete moves to Trash; permanent delete calls `DELETE`)
    let mut deleted_ids: Vec<String> = Vec::new();
    let flush_deletions = |ids: &mut Vec<String>, report: &mut WriteBackReport| {
        if ids.is_empty() {
            return;
        }
        match service.deleted(ids) {
            Ok(()) => report.deleted += ids.len(),
            Err(_) => report.waiting += ids.len(),
        }
        ids.clear();
    };
    for deletion in deletions {
        unsettled -= 1;
        let ids = vec![deletion.message_id.clone()];
        let target = SyncTarget {
            account_id: account.to_owned(),
            mailbox_source_id: source.to_owned(),
            folder_id: deletion.folder_id.clone(),
            uid_validity: deletion.uid_validity,
        };
        let item = match lookup(service, target, deletion.uid).await {
            Ok(Some(item)) => item,
            Ok(None) => {
                deletion_impossible(service.as_ref(), &ids, &mut report);
                continue;
            }
            Err(_) => {
                report.waiting += 1;
                continue;
            }
        };
        let outcome = match deletion.target_remote_name.as_deref() {
            Some(trash_folder_id) => client
                .move_message(&item.item_id, trash_folder_id)
                .await
                .map(|_| ()),
            None => client.delete_message(&item.item_id).await,
        };
        match outcome {
            Ok(()) | Err(GraphError::NotFound) => deleted_ids.push(deletion.message_id),
            Err(GraphError::SignInRequired) => {
                flush_deletions(&mut deleted_ids, &mut report);
                return RoundEnd::Blocked;
            }
            Err(GraphError::Authentication) => {
                flush_deletions(&mut deleted_ids, &mut report);
                report.waiting += 1 + unsettled;
                return RoundEnd::OAuthRejected(report);
            }
            Err(GraphError::Forbidden) => {
                flush_deletions(&mut deleted_ids, &mut report);
                return RoundEnd::ProviderPolicy;
            }
            Err(err) if err.is_unavailable() => {
                flush_deletions(&mut deleted_ids, &mut report);
                report.waiting += 1 + unsettled;
                return stopped(service, account, report).await;
            }
            Err(_) => deletion_refused(service.as_ref(), &ids, &mut report),
        }
    }
    flush_deletions(&mut deleted_ids, &mut report);
    report.next_deletion_in = next_deletion_in(service, account).await;
    if report.waiting > 0 {
        RoundEnd::Retry(report)
    } else {
        RoundEnd::Done(report)
    }
}

async fn stopped(
    service: &Arc<Mutex<AccountService>>,
    account: &str,
    mut report: WriteBackReport,
) -> RoundEnd {
    report.next_deletion_in = next_deletion_in(service, account).await;
    RoundEnd::Retry(report)
}

async fn lookup(
    service: &Arc<Mutex<AccountService>>,
    target: SyncTarget,
    uid: u32,
) -> Result<Option<GraphItemRecord>, AppError> {
    let service = service.clone();
    tokio::task::spawn_blocking(move || {
        crate::accounts::lock_service(&service).graph_item(&target, uid)
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::Internal))?
}

async fn assign_moved_uid(
    service: &Arc<Mutex<AccountService>>,
    target: SyncTarget,
    item_id: String,
    change_key: Option<String>,
) -> Result<Option<u32>, AppError> {
    let service = service.clone();
    tokio::task::spawn_blocking(move || {
        let mut service = crate::accounts::lock_service(&service);
        let initial_since = (Utc::now().date_naive() - Duration::days(30)).to_string();
        if service
            .ensure_generation(&target, &initial_since)?
            .is_none()
        {
            return Ok(None);
        }
        let assigned = service.graph_assign(&target, &[(item_id, change_key)])?;
        Ok(assigned.and_then(|items| items.first().map(|item| item.uid)))
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::Internal))?
}
