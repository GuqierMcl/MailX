//! Carries out moves to another folder of the same account on the server and
//! finds where each message went. See `docs/architecture/mail-move.md`.
use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;

use crate::{
    AppError,
    accounts::AccountService,
    imap::{CopyUid, ImapError, Session},
    storage::moves::{MoveLanding, PendingMove},
};

/// The store operations moving needs, split from the other queues so the
/// decisions below run in tests without a database.
pub(crate) trait MoveQueue: Send + Sync {
    /// The target's generation and next UID, read before the first attempt.
    fn note_target(
        &self,
        message_ids: &[String],
        uid_validity: u32,
        uid_next: Option<u32>,
    ) -> Result<(), AppError>;
    /// The server moved these: `landed` at a known place, `lost` somewhere
    /// in the target that could not be told.
    fn moved(&self, landed: &[MoveLanding], lost: &[String]) -> Result<(), AppError>;
    /// The server refused this time. Returns how many were given back for
    /// having failed too often.
    fn refused(&self, message_ids: &[String]) -> Result<u32, AppError>;
    /// The server can never do it; give the messages back now.
    fn impossible(&self, message_ids: &[String]) -> Result<u32, AppError>;
}

impl MoveQueue for Mutex<AccountService> {
    fn note_target(
        &self,
        message_ids: &[String],
        uid_validity: u32,
        uid_next: Option<u32>,
    ) -> Result<(), AppError> {
        crate::accounts::lock_service(self).note_move_target(message_ids, uid_validity, uid_next)
    }

    fn moved(&self, landed: &[MoveLanding], lost: &[String]) -> Result<(), AppError> {
        crate::accounts::lock_service(self).finish_moves(landed, lost)
    }

    fn refused(&self, message_ids: &[String]) -> Result<u32, AppError> {
        crate::accounts::lock_service(self).move_attempt_failed(message_ids)
    }

    fn impossible(&self, message_ids: &[String]) -> Result<u32, AppError> {
        crate::accounts::lock_service(self).abandon_moves(message_ids)
    }
}

/// What one round of moves did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MoveReport {
    /// Messages the server moved (with or without a known new UID).
    pub(crate) moved: usize,
    /// Moves that could not be done; their messages show in the source again.
    pub(crate) given_back: usize,
    /// Moves that stay queued and will be tried again.
    pub(crate) waiting: usize,
}

fn ids(moves: &[PendingMove]) -> Vec<String> {
    moves.iter().map(|m| m.message_id.clone()).collect()
}

fn refuse(queue: &dyn MoveQueue, moves: &[PendingMove], report: &mut MoveReport) {
    if moves.is_empty() {
        return;
    }
    // A store error leaves the rows claimed; the next round tries again.
    let given_back = queue.refused(&ids(moves)).unwrap_or(0) as usize;
    report.given_back += given_back;
    report.waiting += moves.len().saturating_sub(given_back);
}

fn give_up(queue: &dyn MoveQueue, moves: &[PendingMove], report: &mut MoveReport) {
    match queue.impossible(&ids(moves)) {
        Ok(given_back) => report.given_back += given_back as usize,
        Err(_) => report.waiting += moves.len(),
    }
}

fn record(queue: &dyn MoveQueue, landed: &[MoveLanding], lost: &[String], report: &mut MoveReport) {
    if landed.is_empty() && lost.is_empty() {
        return;
    }
    match queue.moved(landed, lost) {
        Ok(()) => report.moved += landed.len() + lost.len(),
        // The server is done; the next round finds the UIDs gone from the
        // source and looks for them in the target again.
        Err(_) => report.waiting += landed.len() + lost.len(),
    }
}

/// Moves `moves` over `session`, one source folder and target at a time.
///
/// `UID MOVE` when the server has it, else `UID COPY`, `\Deleted` and
/// `UID EXPUNGE` under `UIDPLUS`; a plain `EXPUNGE` is never sent, so a server
/// with neither gets the moves given back. The new UID comes from `COPYUID`;
/// without it the target is searched by `Message-ID` above the `UIDNEXT` read
/// before the first attempt, and only a single match is taken. A retry first
/// checks which messages already left the source, so a move that reached the
/// server before a lost connection or a quit is not sent twice.
pub(crate) async fn push_moves(
    session: &mut Session,
    queue: &dyn MoveQueue,
    moves: Vec<PendingMove>,
) -> Result<MoveReport, ImapError> {
    let mut report = MoveReport::default();
    let can_move = session.supports("MOVE");
    let expunges = session.supports("UIDPLUS");
    type Group = (String, u32, String);
    let mut groups: BTreeMap<Group, Vec<PendingMove>> = BTreeMap::new();
    for pending in moves {
        groups
            .entry((
                pending.folder_remote_name.clone(),
                pending.uid_validity,
                pending.target_remote_name.clone(),
            ))
            .or_default()
            .push(pending);
    }
    for ((source, uid_validity, target), mut group) in groups {
        if !(can_move || expunges) {
            give_up(queue, &group, &mut report);
            continue;
        }
        // Rows that already reached this point once may be on the server
        // side of the move already.
        let retried: HashSet<String> = group
            .iter()
            .filter(|m| m.target_uid_validity.is_some())
            .map(|m| m.message_id.clone())
            .collect();
        let fresh: Vec<String> = group
            .iter()
            .filter(|m| m.target_uid_validity.is_none())
            .map(|m| m.message_id.clone())
            .collect();
        if !fresh.is_empty() {
            let info = match session.examine(&target).await {
                Ok(info) => info,
                Err(error) if error.session_usable() => {
                    refuse(queue, &group, &mut report);
                    continue;
                }
                Err(error) => return Err(error),
            };
            if queue
                .note_target(&fresh, info.uid_validity, info.uid_next)
                .is_err()
            {
                report.waiting += group.len();
                continue;
            }
            for pending in group.iter_mut().filter(|m| m.target_uid_validity.is_none()) {
                pending.target_uid_validity = Some(info.uid_validity);
                pending.target_uid_next = info.uid_next.filter(|next| *next > 0);
            }
        }
        let mailbox = match session.select(&source).await {
            Ok(mailbox) => mailbox,
            Err(error) if error.session_usable() => {
                refuse(queue, &group, &mut report);
                continue;
            }
            Err(error) => return Err(error),
        };
        if mailbox.uid_validity != uid_validity {
            // The UIDs belong to an older generation of this folder.
            give_up(queue, &group, &mut report);
            continue;
        }
        if mailbox.read_only {
            refuse(queue, &group, &mut report);
            continue;
        }
        let retried_uids: Vec<u32> = group
            .iter()
            .filter(|m| retried.contains(&m.message_id))
            .map(|m| m.uid)
            .collect();
        let still_there: HashSet<u32> = if retried_uids.is_empty() {
            HashSet::new()
        } else {
            match session
                .search_uids(&retried_uids, mailbox.uid_validity)
                .await
            {
                Ok(uids) => uids.into_iter().collect(),
                Err(error) if error.session_usable() => {
                    refuse(queue, &group, &mut report);
                    continue;
                }
                Err(error) => return Err(error),
            }
        };
        let (to_move, gone): (Vec<PendingMove>, Vec<PendingMove>) = group
            .into_iter()
            .partition(|m| !retried.contains(&m.message_id) || still_there.contains(&m.uid));
        let mut copy: Option<CopyUid> = None;
        let mut moved = gone;
        if !to_move.is_empty() {
            let uids: Vec<u32> = to_move.iter().map(|m| m.uid).collect();
            let result = if can_move {
                session.uid_move(&uids, &target).await
            } else {
                match session.uid_copy(&uids, &target).await {
                    Ok(copied) => {
                        // The copy is in the target now. If the original
                        // cannot be removed it stays too; the header sync
                        // then shows it in the source as a new message.
                        let removed = match session.mark_deleted(&uids).await {
                            Ok(()) => session.uid_expunge(&uids).await,
                            Err(error) => Err(error),
                        };
                        match removed {
                            Err(error) if !error.session_usable() => {
                                if let Some(copied) = &copied {
                                    let landed = land(&to_move, copied);
                                    record(queue, &landed, &[], &mut report);
                                }
                                return Err(error);
                            }
                            _ => Ok(copied),
                        }
                    }
                    Err(error) => Err(error),
                }
            };
            match result {
                Ok(copied) => {
                    copy = copied;
                    moved.extend(to_move);
                }
                Err(error) if error.session_usable() => refuse(queue, &to_move, &mut report),
                // Rows already gone from the source are found next round.
                Err(error) => return Err(error),
            }
        }
        if moved.is_empty() {
            continue;
        }
        let mut landed = copy
            .as_ref()
            .map(|copy| land(&moved, copy))
            .unwrap_or_default();
        let found: HashSet<String> = landed.iter().map(|l| l.message_id.clone()).collect();
        let unresolved: Vec<&PendingMove> = moved
            .iter()
            .filter(|m| !found.contains(&m.message_id))
            .collect();
        let mut lost: Vec<String> = Vec::new();
        if !unresolved.is_empty() {
            match find_moved(session, &target, &unresolved, &landed).await {
                Ok((more, missing)) => {
                    landed.extend(more);
                    lost.extend(missing);
                }
                Err(error) => {
                    record(queue, &landed, &[], &mut report);
                    return Err(error);
                }
            }
        }
        record(queue, &landed, &lost, &mut report);
    }
    Ok(report)
}

/// The landings `copy` reports for `moves`, in the generation each move noted.
fn land(moves: &[PendingMove], copy: &CopyUid) -> Vec<MoveLanding> {
    moves
        .iter()
        .filter(|m| m.target_uid_validity == Some(copy.uid_validity))
        .filter_map(|m| {
            copy.destination(m.uid).map(|uid| MoveLanding {
                message_id: m.message_id.clone(),
                uid_validity: copy.uid_validity,
                uid,
            })
        })
        .collect()
}

/// Looks for moved messages without a `COPYUID` answer in the target, by
/// `Message-ID`, among UIDs the target handed out since the move began. A
/// message is placed only when exactly one UID matches and no other message
/// of this round took it; the rest are returned as lost.
async fn find_moved(
    session: &mut Session,
    target: &str,
    moves: &[&PendingMove],
    landed: &[MoveLanding],
) -> Result<(Vec<MoveLanding>, Vec<String>), ImapError> {
    let lost = |moves: &[&PendingMove]| moves.iter().map(|m| m.message_id.clone()).collect();
    let mailbox = match session.examine(target).await {
        Ok(mailbox) => mailbox,
        Err(error) if error.session_usable() => return Ok((vec![], lost(moves))),
        Err(error) => return Err(error),
    };
    let mut taken: HashSet<u32> = landed.iter().map(|l| l.uid).collect();
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for pending in moves {
        let (Some(validity), Some(from), Some(header)) = (
            pending.target_uid_validity,
            pending.target_uid_next,
            pending.message_id_header.as_deref(),
        ) else {
            missing.push(pending.message_id.clone());
            continue;
        };
        if validity != mailbox.uid_validity {
            missing.push(pending.message_id.clone());
            continue;
        }
        match session.search_moved(from, header, mailbox).await {
            Ok(Some(uids)) if uids.len() == 1 && !taken.contains(&uids[0]) => {
                taken.insert(uids[0]);
                found.push(MoveLanding {
                    message_id: pending.message_id.clone(),
                    uid_validity: validity,
                    uid: uids[0],
                });
            }
            Ok(_) => missing.push(pending.message_id.clone()),
            Err(error) if error.session_usable() => missing.push(pending.message_id.clone()),
            Err(error) => return Err(error),
        }
    }
    Ok((found, missing))
}

#[cfg(test)]
mod tests;
