//! Exactly one terminal transition for a claimed move. Worker snapshots may
//! outlive an account, a folder, or an earlier move of the same local id.
use rusqlite::{OptionalExtension, Transaction, params};

use super::{
    MAX_MOVE_ATTEMPTS, MoveExit, PendingMove, Storage, Utc, clear_archive, exit_execution,
    give_back,
    journal::{self, Step},
    read_moves, search_index, timestamp, transfer,
};
use crate::{
    AppError, ErrorCode,
    storage::{reply_watches, set_aside, snoozes},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// A server mapping was saved. The UID can be a local Graph/EWS surrogate.
    Land(u32),
    /// Only a definite rejection without side effects is eligible for retry.
    Refused,
    /// Authentication or policy rejected the request before execution.
    Blocked,
    Return,
    Verify {
        reason: &'static str,
        pending: bool,
        source_gone: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    Confirmed(PositionChange),
    Returned,
    Pending,
    Unresolved,
    Retry,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Position {
    pub folder: String,
    pub generation: u32,
    pub uid: u32,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PositionChange {
    pub account: String,
    pub source: String,
    pub message: String,
    pub from: Position,
    pub to: Position,
    pub absorbed: Option<(String, i64)>,
}

impl Storage {
    pub(crate) fn settle_move(
        &mut self,
        m: &PendingMove,
        decision: Decision,
    ) -> Result<Outcome, AppError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let Some(current) = read_moves(
            &tx,
            &m.progress.account_id,
            "WHERE v.message_id=?1 AND v.account_id=?2 AND v.started=1",
            params![m.message_id, m.progress.account_id],
        )?
        .pop() else {
            return Ok(Outcome::Stale);
        };
        if current.pending != *m {
            return Ok(Outcome::Stale);
        }
        let outcome = match decision {
            Decision::Verify {
                reason,
                pending,
                source_gone,
            } => verify(&tx, m, reason, pending, source_gone)?,
            _ if !current.source_ok => verify(&tx, m, "source_changed", false, false)?,
            Decision::Return => returned(&tx, m)?,
            Decision::Refused | Decision::Blocked => {
                if !matches!(m.progress.step, Step::Unsent | Step::Moving | Step::Copying) {
                    return Ok(Outcome::Stale);
                }
                if decision == Decision::Refused && m.attempts >= MAX_MOVE_ATTEMPTS - 1 {
                    returned(&tx, m)?
                } else {
                    tx.execute(
                        "UPDATE message_moves SET attempts=attempts+?2, step='unsent', method=NULL,
                             attempt_id=NULL, target_uid_validity=NULL, target_uid_next=NULL
                         WHERE message_id=?1",
                        params![m.message_id, decision == Decision::Refused],
                    )?;
                    Outcome::Retry
                }
            }
            Decision::Land(uid) => {
                if !current.target_ok || !mapping_matches(&tx, m, uid)? {
                    verify(&tx, m, "invalid_mapping", false, false)?
                } else {
                    let target = tx.query_row(
                        "SELECT f.role,c.uid_validity FROM folders f
                                LEFT JOIN folder_sync_cursors c ON c.folder_id=f.id WHERE f.id=?1",
                        [&m.target_folder_id],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<u32>>(1)?)),
                    )?;
                    match target.1 {
                        None => verify(&tx, m, "waiting_for_cursor", true, true)?,
                        Some(generation) if Some(generation) == m.target_uid_validity => {
                            match land(&tx, m, generation, uid)? {
                                Some(change) => {
                                    exit_execution(&tx, &m.message_id, MoveExit::Confirmed)?;
                                    finish_landing(&tx, m, &target.0, &timestamp(Utc::now()))?;
                                    Outcome::Confirmed(change)
                                }
                                None => verify(&tx, m, "target_conflict", false, true)?,
                            }
                        }
                        Some(_) => verify(&tx, m, "target_changed", false, true)?,
                    }
                }
            }
        };
        tx.commit()?;
        if matches!(outcome, Outcome::Confirmed(_)) {
            self.backup_notify.notify_one()
        }
        Ok(outcome)
    }
}

fn returned(tx: &Transaction<'_>, m: &PendingMove) -> Result<Outcome, AppError> {
    if !give_back(tx, &m.message_id, MoveExit::Returned)? {
        return Ok(Outcome::Stale);
    }
    search_index::refresh_message(tx, &m.message_id)?;
    Ok(Outcome::Returned)
}

fn verify(
    tx: &Transaction<'_>,
    m: &PendingMove,
    reason: &str,
    pending: bool,
    source_gone: bool,
) -> Result<Outcome, AppError> {
    if !journal::handoff(tx, m, reason, pending, source_gone)? {
        return Ok(Outcome::Stale);
    }
    Ok(if pending {
        Outcome::Pending
    } else {
        Outcome::Unresolved
    })
}

pub(in crate::storage) const TARGET_CLAIMED: &str = "SELECT
    EXISTS(SELECT 1 FROM message_moves WHERE target_folder_id=?1 AND target_uid_validity=?2
           AND receipt_uid=?3 AND message_id<>?4)
    OR EXISTS(SELECT 1 FROM message_move_resolutions WHERE target_folder_id=?1 AND target_uid_validity=?2
           AND receipt_uid=?3 AND message_id<>?4)";

pub(in crate::storage) const REMOTE_MAPPING: &str = "SELECT CASE method
          WHEN 'graph' THEN EXISTS(SELECT 1 FROM graph_items g WHERE g.folder_id=v.target_folder_id
           AND g.item_id=?2 AND g.uid=?3 AND g.account_id=v.account_id AND g.mailbox_source_id=v.mailbox_source_id)
          WHEN 'ews' THEN EXISTS(SELECT 1 FROM ews_items e WHERE e.folder_id=v.target_folder_id
           AND e.item_id=?2 AND e.uid=?3 AND e.account_id=v.account_id AND e.mailbox_source_id=v.mailbox_source_id)
          ELSE 0 END AND NOT EXISTS(SELECT 1 FROM message_moves other
          WHERE other.target_folder_id=v.target_folder_id AND other.receipt_remote_id=?2 AND other.message_id<>?1)
          AND NOT EXISTS(SELECT 1 FROM message_move_resolutions other WHERE other.target_folder_id=v.target_folder_id
          AND other.receipt_remote_id=?2 AND other.message_id<>?1)
          FROM message_moves v WHERE message_id=?1";

fn mapping_matches(tx: &Transaction<'_>, m: &PendingMove, uid: u32) -> Result<bool, AppError> {
    let p = &m.progress;
    if uid == 0 || p.step != Step::Moved || p.attempt.is_none() || m.target_uid_validity.is_none() {
        return Ok(false);
    }
    if let Some(remote) = &p.remote_id {
        // Never let a stale local UID assignment substitute a different item.
        return Ok(tx
            .prepare_cached(REMOTE_MAPPING)?
            .query_row(params![m.message_id, remote, uid], |r| r.get(0))?);
    }
    let conflict: bool = tx.prepare_cached(TARGET_CLAIMED)?.query_row(
        params![m.target_folder_id, m.target_uid_validity, uid, m.message_id],
        |r| r.get(0),
    )?;
    Ok(!conflict && p.receipt_uid == Some(uid))
}

/// Returns None before modifying either record if they cannot be combined.
pub(super) fn land(
    tx: &Transaction<'_>,
    m: &PendingMove,
    generation: u32,
    uid: u32,
) -> Result<Option<PositionChange>, AppError> {
    let p = &m.progress;
    if p.remote_id.is_none() && crate::storage::message_identity::move_conflict(tx, m, uid)? {
        return Ok(None);
    }
    let mut change = PositionChange {
        account: p.account_id.clone(),
        source: p.source_id.clone(),
        message: m.message_id.clone(),
        from: Position {
            folder: m.folder_id.clone(),
            generation: m.uid_validity,
            uid: m.uid,
            version: p.position,
        },
        to: Position {
            folder: m.target_folder_id.clone(),
            generation,
            uid,
            version: 0,
        },
        absorbed: None,
    };
    let occupied = tx.prepare_cached(
        "SELECT id,coalesce((SELECT position_version FROM message_versions WHERE message_id=messages.id),0) FROM messages WHERE folder_id=?1 AND uid_validity=?2 AND uid=?3",
    )?.query_row(params![change.to.folder,generation,uid], |r| {
        Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))
    }).optional()?;
    if let Some((other, version)) = occupied {
        if version != 0 || !transfer::compatible(tx, &change, &other)? {
            return Ok(None);
        }
        // During verification the synced copy owns the displayed count. A
        // direct landing already has the source's optimistic count instead.
        tx.execute(
            "UPDATE folders SET unread_count=MAX(0,unread_count+
                (SELECT t.is_read-s.is_read FROM messages s JOIN messages t ON t.id=?2 WHERE s.id=?1))
             WHERE id=?3 AND synced_at<>'' AND EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=?1)",
            params![change.message, other, change.to.folder],
        )?;
        change.absorbed = Some((other, version));
    }
    let backup = crate::storage::backup::movement::before_landing(tx, &change)?;
    let stamp = timestamp(Utc::now());
    if let Some((other, version)) = &change.absorbed {
        transfer::absorb(tx, &change, other, *version)?;
    }
    journal::detach_body(tx, &m.message_id)?;
    let moved = tx.execute(
        "UPDATE messages SET folder_id=?2, uid_validity=?3, uid=?4, remote_state='present',
             sync_link_state='linked', updated_at=?5 WHERE id=?1 AND account_id=?6 AND mailbox_source_id=?7",
        params![m.message_id,m.target_folder_id,generation,uid,stamp,p.account_id,p.source_id],
    )?;
    if moved != 1 {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    if p.remote_id.is_some() {
        // An Exchange move can hand back a new item or version. The receipt
        // establishes delivery continuity, not byte equality. Keep the file
        // reference protected until a full read of this mapping completes.
        tx.execute(
            "INSERT OR REPLACE INTO message_content_pending(message_id,rebound)
            SELECT id,0 FROM messages WHERE id=?1 AND body_retention<>'authoritative'",
            [&m.message_id],
        )?;
    }
    change.to.version = tx.query_row(
        "SELECT coalesce((SELECT position_version FROM message_versions WHERE message_id=?1),0)",
        [&m.message_id],
        |r| r.get(0),
    )?;
    if let Some(backup) = backup {
        backup.follow(tx, &change, p.remote_id.is_some())?;
    }
    Ok(Some(change))
}

/// Resolve object keys only after dropping the execution or isolation row.
/// Both paths are still inside the same transaction as the position change.
pub(super) fn finish_landing(
    tx: &Transaction<'_>,
    m: &PendingMove,
    role: &str,
    stamp: &str,
) -> Result<(), AppError> {
    if role == "inbox" {
        // Moving to Inbox explicitly supersedes even an unresolved legacy
        // archive. Guard against a later replay after further identity repair.
        let key = crate::storage::organization::key(tx, &m.message_id)?;
        crate::storage::organization::decide(
            tx,
            &m.progress.account_id,
            &m.progress.source_id,
            &key,
            "inbox",
            true,
        )?;
        clear_archive(tx, &m.message_id)?;
    } else {
        snoozes::clear_orphaned_for_message(tx, &m.message_id)?;
        set_aside::clear_orphaned_for_message(tx, &m.message_id)?;
    }
    if matches!(role, "trash" | "junk" | "drafts") {
        reply_watches::clear_orphaned_for_message(tx, &m.message_id)?;
    }
    search_index::refresh_message(tx, &m.message_id)?;
    crate::storage::flag_changes::reconcile_object_flags(tx, &[&m.message_id], stamp)?;
    Ok(())
}

pub(in crate::storage) const CURRENT_RECEIPT: &str = "SELECT EXISTS(SELECT 1 FROM message_moves v
          JOIN accounts a ON a.id=v.account_id AND a.mailbox_source_id=v.mailbox_source_id
          JOIN folders f ON f.id=v.target_folder_id AND f.mailbox_source_id=v.mailbox_source_id
          WHERE v.message_id=?1 AND v.attempt_id=?2 AND v.batch_id=?3 AND v.method=?4 AND v.step='moved'
          AND v.receipt_remote_id=?5 AND v.receipt_change_key IS ?6 AND v.target_folder_id=?7
          AND v.mailbox_source_id=?8 AND v.account_id=?9 AND a.revision=?10 AND f.selectable=1
          AND f.remote_name=?11 AND f.account_id=v.account_id AND v.target_uid_validity=?12)";

impl Storage {
    /// Recheck the exact receipt under the account lock before allocating a
    /// surrogate. A sync that already allocated it owns the latest change key.
    pub(crate) fn map_move_receipt(
        &mut self,
        m: &PendingMove,
        command: journal::Command,
    ) -> Result<Option<u32>, AppError> {
        let p = &m.progress;
        let Some(remote) = &p.remote_id else {
            return Ok(None);
        };
        let method = match command {
            journal::Command::Graph => "graph",
            journal::Command::Ews => "ews",
            _ => return Ok(None),
        };
        let graph = command == journal::Command::Graph;
        let current: bool = self.db.prepare_cached(CURRENT_RECEIPT)?.query_row(
            params![
                m.message_id,
                p.attempt,
                p.batch_id,
                method,
                remote,
                p.change_key,
                m.target_folder_id,
                p.source_id,
                p.account_id,
                p.revision,
                m.target_remote_name,
                super::PROXY_GENERATION.get()
            ],
            |r| r.get(0),
        )?;
        if !current {
            return Ok(None);
        }
        let target = crate::storage::messages::SyncTarget {
            account_id: p.account_id.clone(),
            mailbox_source_id: p.source_id.clone(),
            folder_id: m.target_folder_id.clone(),
            uid_validity: super::PROXY_GENERATION.get(),
        };
        let since = (Utc::now().date_naive() - chrono::Duration::days(30)).to_string();
        if self.ensure_generation(&target, &since)?.is_none() {
            return Ok(None);
        }
        let sql = if graph {
            "SELECT uid FROM graph_items WHERE folder_id=?1 AND item_id=?2 AND account_id=?3 AND mailbox_source_id=?4"
        } else {
            "SELECT uid FROM ews_items WHERE folder_id=?1 AND item_id=?2 AND account_id=?3 AND mailbox_source_id=?4"
        };
        if let Some(uid) = self
            .db
            .prepare_cached(sql)?
            .query_row(
                params![m.target_folder_id, remote, p.account_id, p.source_id],
                |r| r.get(0),
            )
            .optional()?
        {
            return Ok(Some(uid));
        }
        let items = [(remote.clone(), p.change_key.clone())];
        if graph {
            Ok(self
                .graph_assign(&target, &items)?
                .and_then(|v| v.first().map(|i| i.uid)))
        } else {
            Ok(self
                .ews_assign(&target, &items)?
                .and_then(|v| v.first().map(|i| i.uid)))
        }
    }
}
