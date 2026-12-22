//! EWS executes the shared flag, move, and deletion queues and reports their normal outcomes.
use chrono::{Duration, Utc};

use super::*;
use crate::{
    accounts::sync_plan::EwsPlan,
    ews::{EwsClient, EwsError},
    storage::{
        ews::{EwsItem, UID_VALIDITY},
        messages::SyncTarget,
        moves::{MoveLanding, PendingMove},
    },
};

pub(super) async fn run(
    service: &Arc<Mutex<AccountService>>,
    account: &str,
    plan: EwsPlan,
    changes: Vec<PendingChange>,
    moves: Vec<PendingMove>,
    deletions: Vec<PendingDeletion>,
    report: WriteBackReport,
) -> RoundEnd {
    let queued = changes.len() + moves.len() + deletions.len();
    let mut client =
        match EwsClient::connect(&plan.route, &plan.endpoint, &plan.user, &plan.password).await {
            Ok(client) => client,
            Err(error) => return failed(error, queued),
        };
    push(
        service,
        account,
        &plan.mailbox_source_id,
        &mut client,
        changes,
        moves,
        deletions,
        report,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn push(
    service: &Arc<Mutex<AccountService>>,
    account: &str,
    source: &str,
    client: &mut EwsClient,
    changes: Vec<PendingChange>,
    moves: Vec<PendingMove>,
    deletions: Vec<PendingDeletion>,
    mut report: WriteBackReport,
) -> RoundEnd {
    // Work not yet settled; all of it stays queued if the round stops early.
    let mut unsettled = changes.len() + moves.len() + deletions.len();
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
    for (_, changes) in groups {
        unsettled -= changes.len();
        let first = &changes[0];
        let target = SyncTarget {
            account_id: first.account_id.clone(),
            mailbox_source_id: first.mailbox_source_id.clone(),
            folder_id: first.folder_id.clone(),
            uid_validity: first.uid_validity,
        };
        let item = match lookup(service, target, first.uid).await {
            Ok(Some(item)) => item,
            // A stale/missing mapping must never become a write against an IMAP uid.
            _ => {
                retried_changes.extend(changes);
                continue;
            }
        };
        let (basic_changes, response_changes): (Vec<_>, Vec<_>) = changes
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
            match client
                .set_flags(&item.item_id, item.change_key.as_deref(), read, starred)
                .await
            {
                Ok(()) => {
                    // Queue::finish_many confirms the exact value sent; a newer
                    // toggle made during this request stays queued.
                    finished_changes.extend(basic_changes);
                }
                Err(EwsError::Authentication | EwsError::AuthUnsupported) => {
                    flush_flags(&mut finished_changes, &mut retried_changes, &mut report);
                    return RoundEnd::Blocked;
                }
                Err(error) if unavailable(&error) => {
                    flush_flags(&mut finished_changes, &mut retried_changes, &mut report);
                    report.waiting += basic_changes.len() + response_changes.len() + unsettled;
                    return stopped(service, account, report).await;
                }
                Err(_) => {
                    retried_changes.extend(basic_changes);
                }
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
                    Err(EwsError::Authentication | EwsError::AuthUnsupported) => {
                        flush_flags(&mut finished_changes, &mut retried_changes, &mut report);
                        return RoundEnd::Blocked;
                    }
                    Err(error) if unavailable(&error) => {
                        flush_flags(&mut finished_changes, &mut retried_changes, &mut report);
                        report.waiting += response_changes.len() + unsettled;
                        return stopped(service, account, report).await;
                    }
                    Err(_) => {
                        // Extended MAPI property writes can be refused by strict Exchange servers;
                        // keep the response flag locally rather than retrying forever.
                        let _ = service.local_many(&response_changes);
                    }
                }
            }
        }
    }
    flush_flags(&mut finished_changes, &mut retried_changes, &mut report);

    // 2. Server moves (`MoveItem`)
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
            .move_item(&item.item_id, &pending.target_remote_name)
            .await
        {
            Ok(Some((new_item_id, new_change_key))) => {
                let target_sync = SyncTarget {
                    account_id: account.to_owned(),
                    mailbox_source_id: source.to_owned(),
                    folder_id: pending.target_folder_id.clone(),
                    uid_validity: UID_VALIDITY,
                };
                match assign_moved_uid(service, target_sync, new_item_id, new_change_key).await {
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
            Ok(None) => match MoveQueue::moved(service.as_ref(), &[], &ids) {
                Ok(()) => report.moved += 1,
                Err(_) => report.waiting += 1,
            },
            Err(EwsError::NotFound) if already_tried => {
                // Previous attempt likely moved the item before disconnect.
                match MoveQueue::moved(service.as_ref(), &[], &ids) {
                    Ok(()) => report.moved += 1,
                    Err(_) => report.waiting += 1,
                }
            }
            Err(EwsError::NotFound) => {
                if let Ok(count) = MoveQueue::impossible(service.as_ref(), &ids) {
                    report.moves_given_back += count as usize;
                } else {
                    report.waiting += 1;
                }
            }
            Err(EwsError::Server { code })
                if matches!(
                    code.as_str(),
                    "ErrorFolderNotFound" | "ErrorInvalidFolderId"
                ) =>
            {
                if let Ok(count) = MoveQueue::impossible(service.as_ref(), &ids) {
                    report.moves_given_back += count as usize;
                } else {
                    report.waiting += 1;
                }
            }
            Err(EwsError::Authentication | EwsError::AuthUnsupported) => {
                return RoundEnd::Blocked;
            }
            Err(error) if unavailable(&error) => {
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

    // Keep the shared undo deadline, claims, retry cap and tombstone cleanup.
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
        match client
            .delete(
                &item.item_id,
                item.change_key.as_deref(),
                deletion.target_remote_name.is_none(),
            )
            .await
        {
            Ok(()) | Err(EwsError::NotFound) => deleted_ids.push(deletion.message_id),
            Err(EwsError::Authentication | EwsError::AuthUnsupported) => {
                flush_deletions(&mut deleted_ids, &mut report);
                return RoundEnd::Blocked;
            }
            // Claimed rows come back next round; the attempt cap is not spent.
            Err(error) if unavailable(&error) => {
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

/// The connection or Exchange itself failed, which says nothing about the
/// item: like an IMAP transport error, the round ends and every unsettled
/// change keeps its attempts. Only a refusal of the item itself counts
/// towards giving it back.
fn unavailable(error: &EwsError) -> bool {
    match error {
        EwsError::Net(_) | EwsError::Timeout | EwsError::Protocol | EwsError::Unknown => true,
        EwsError::Server { code } => matches!(
            code.as_str(),
            "ErrorServerBusy" | "ErrorExceededConnectionCount" | "ErrorMailboxStoreUnavailable"
        ),
        _ => false,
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
) -> Result<Option<EwsItem>, AppError> {
    let service = service.clone();
    tokio::task::spawn_blocking(move || {
        crate::accounts::lock_service(&service).ews_item(&target, uid)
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
        let assigned = service.ews_assign(&target, &[(item_id, change_key)])?;
        Ok(assigned.and_then(|items| items.first().map(|item| item.uid)))
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::Internal))?
}

fn failed(error: EwsError, waiting: usize) -> RoundEnd {
    match error {
        EwsError::Authentication | EwsError::AuthUnsupported => RoundEnd::Blocked,
        error => failed_round(crate::sync::ews::error(error), waiting),
    }
}

#[cfg(test)]
mod tests;
