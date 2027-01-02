//! Persistence boundaries for one actual remote write. Workers never hold a
//! database transaction across network I/O. A stale item vetoes an entire
//! outbound command, but cannot invalidate a sibling's received mapping.
use super::{
    AppError, ErrorCode, PendingMove, Storage, Transaction, Utc, Uuid, params, search_index,
    timestamp,
};
use crate::storage::with_durable_synchronous_mut;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Move,
    Copy,
    MarkDeleted,
    Expunge,
    Graph,
    Ews,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    Unsent,
    Unknown,
    Moving,
    Copying,
    Copied,
    Marking,
    Marked,
    Expunging,
    Moved,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Self::Unsent => "unsent",
            Self::Unknown => "unknown",
            Self::Moving => "moving",
            Self::Copying => "copying",
            Self::Copied => "copied",
            Self::Marking => "marking",
            Self::Marked => "marked",
            Self::Expunging => "expunging",
            Self::Moved => "moved",
        }
    }

    pub(in crate::storage) fn parse(value: &str) -> Result<Self, AppError> {
        [
            Self::Unsent,
            Self::Unknown,
            Self::Moving,
            Self::Copying,
            Self::Copied,
            Self::Marking,
            Self::Marked,
            Self::Expunging,
            Self::Moved,
        ]
        .into_iter()
        .find(|s| s.name() == value)
        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Progress {
    pub batch_id: String,
    pub account_id: String,
    pub source_id: String,
    pub revision: u32,
    pub position: i64,
    pub attempt: Option<String>,
    pub step: Step,
    pub receipt_uid: Option<u32>,
    pub remote_id: Option<String>,
    pub change_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Receipt {
    Target(u32),
    /// COPYUID without a successful completion. Neither removal nor retry is authorized.
    UncertainTarget(u32),
    SourceAbsent,
    Remote {
        id: String,
        change_key: Option<String>,
    },
    Marked,
    Expunged,
    Unknown,
}

impl Command {
    pub(crate) fn transition(self, p: &Progress) -> Option<(&'static str, Step)> {
        match (p.step, self) {
            (Step::Unsent, Self::Move) => Some(("move", Step::Moving)),
            (Step::Unsent, Self::Graph) => Some(("graph", Step::Moving)),
            (Step::Unsent, Self::Ews) => Some(("ews", Step::Moving)),
            (Step::Unsent, Self::Copy) => Some(("copy", Step::Copying)),
            (Step::Copied, Self::MarkDeleted) if p.receipt_uid.is_some() => {
                Some(("copy", Step::Marking))
            }
            (Step::Marked, Self::Expunge) if p.receipt_uid.is_some() => {
                Some(("copy", Step::Expunging))
            }
            _ => None,
        }
    }
}

impl Receipt {
    pub(crate) fn apply(&self, p: &mut Progress) -> bool {
        p.step = match (p.step, self) {
            (Step::Moving | Step::Copying, Self::Target(uid)) if *uid > 0 => {
                p.receipt_uid = Some(*uid);
                if p.step == Step::Copying {
                    Step::Copied
                } else {
                    Step::Moved
                }
            }
            (Step::Moving | Step::Copying, Self::UncertainTarget(uid)) if *uid > 0 => {
                p.receipt_uid = Some(*uid);
                Step::Unknown
            }
            (
                Step::Copied | Step::Marked | Step::Marking | Step::Expunging | Step::Unknown,
                Self::SourceAbsent,
            ) if p.receipt_uid.is_some() => Step::Moved,
            (Step::Moving, Self::Remote { id, change_key }) if !id.trim().is_empty() => {
                p.remote_id = Some(id.clone());
                p.change_key = change_key.clone();
                Step::Moved
            }
            (Step::Marking, Self::Marked) => Step::Marked,
            (Step::Expunging, Self::Expunged) => Step::Moved,
            (Step::Moving | Step::Copying | Step::Marking | Step::Expunging, Self::Unknown) => {
                Step::Unknown
            }
            _ => return false,
        };
        true
    }
}

// Guard the remote names as well as the local ids: a folder rename can keep
// its local identity while changing the address used on an open connection.
pub(in crate::storage) const PREPARE: &str =
    "UPDATE message_moves SET attempt_id=?1, method=?2, step=?3,
    target_uid_validity=?4, target_uid_next=?5
    WHERE message_id=?6 AND batch_id=?7 AND attempt_id IS ?8 AND step=?9 AND started=1
      AND account_id=?10 AND mailbox_source_id=?11 AND position_version=?12
      AND folder_id=?13 AND uid_validity=?14 AND uid=?15 AND target_folder_id=?16
      AND (target_uid_validity IS NULL OR (target_uid_validity=?4 AND target_uid_next IS ?5))
      AND receipt_uid IS ?20 AND attempts=?21
      AND EXISTS(SELECT 1 FROM messages m JOIN accounts a ON a.id=m.account_id
        JOIN folders f ON f.id=m.folder_id JOIN folders t ON t.id=?16
        JOIN folder_sync_cursors c ON c.folder_id=m.folder_id
        WHERE m.id=?6 AND m.account_id=?10 AND m.mailbox_source_id=?11 AND coalesce((SELECT position_version FROM message_versions WHERE message_id=m.id),0)=?12
          AND m.folder_id=?13 AND m.uid_validity=?14 AND m.uid=?15 AND c.uid_validity=?14
          AND m.remote_state='present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.sync_link_state='linked'
          AND a.mailbox_source_id=?11 AND a.revision=?17 AND f.remote_name=?18 AND t.remote_name=?19
          AND f.selectable=1 AND t.selectable=1 AND t.mailbox_source_id=?11 AND t.account_id=?10
          AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id=m.id))";

pub(in crate::storage) const SAVE_RECEIPT: &str =
    "UPDATE message_moves SET step=?1,receipt_uid=?2,receipt_remote_id=?3,receipt_change_key=?4
    WHERE message_id=?5 AND batch_id=?6 AND attempt_id=?7 AND step=?8
      AND position_version=?9 AND account_id=?10 AND mailbox_source_id=?11
      AND uid=?12 AND folder_id=?13 AND target_folder_id=?14 AND uid_validity=?15
      AND target_uid_validity=?16
      AND EXISTS(SELECT 1 FROM messages m JOIN accounts a ON a.id=m.account_id
          WHERE m.id=?5 AND coalesce((SELECT position_version FROM message_versions WHERE message_id=m.id),0)=?9 AND m.account_id=?10
            AND m.mailbox_source_id=?11 AND a.mailbox_source_id=?11 AND m.id NOT IN (SELECT message_id FROM message_move_resolutions))";

impl Storage {
    /// Only a successful commit publishes the attempt to the caller.
    pub(crate) fn prepare_move_command(
        &mut self,
        rows: &mut [PendingMove],
        command: Command,
    ) -> Result<bool, AppError> {
        let Some(first) = rows.first() else {
            return Ok(false);
        };
        let Some((method, step)) = command.transition(&first.progress) else {
            return Ok(false);
        };
        let attempt = Uuid::new_v4().to_string();
        let committed = with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for m in rows.iter() {
                let p = &m.progress;
                if matches!(command, Command::MarkDeleted | Command::Expunge) {
                    let conflict: bool = tx
                        .prepare_cached(super::settlement::TARGET_CLAIMED)?
                        .query_row(
                            params![
                                m.target_folder_id,
                                m.target_uid_validity,
                                p.receipt_uid,
                                m.message_id
                            ],
                            |r| r.get(0),
                        )?;
                    if conflict
                        || crate::storage::message_identity::move_conflict(
                            &tx,
                            m,
                            p.receipt_uid.unwrap_or_default(),
                        )?
                    {
                        return Ok(false);
                    }
                }
                if command.transition(p) != Some((method, step))
                    || m.folder_id != first.folder_id
                    || m.uid_validity != first.uid_validity
                    || m.target_folder_id != first.target_folder_id
                    || m.target_uid_validity.is_none()
                    || m.target_uid_validity != first.target_uid_validity
                    || tx.prepare_cached(PREPARE)?.execute(params![
                        attempt,
                        method,
                        step.name(),
                        m.target_uid_validity,
                        m.target_uid_next,
                        m.message_id,
                        p.batch_id,
                        p.attempt,
                        p.step.name(),
                        p.account_id,
                        p.source_id,
                        p.position,
                        m.folder_id,
                        m.uid_validity,
                        m.uid,
                        m.target_folder_id,
                        p.revision,
                        m.folder_remote_name,
                        m.target_remote_name,
                        p.receipt_uid,
                        m.attempts
                    ])? != 1
                {
                    return Ok(false);
                }
            }
            tx.commit()?;
            Ok(true)
        })?;
        if committed {
            for m in rows {
                m.progress.attempt = Some(attempt.clone());
                m.progress.step = step;
            }
        }
        Ok(committed)
    }

    /// Persist only receipts that still refer to this exact invocation. A
    /// failed transaction leaves every in-memory item at the pre-receipt step.
    pub(crate) fn save_move_receipts(
        &mut self,
        rows: &mut [PendingMove],
        receipts: &[Receipt],
    ) -> Result<Vec<bool>, AppError> {
        if rows.len() != receipts.len() {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let mut destinations = std::collections::HashMap::new();
        for (m, receipt) in rows.iter().zip(receipts) {
            if let Receipt::Target(uid) | Receipt::UncertainTarget(uid) = receipt {
                *destinations
                    .entry((&m.target_folder_id, m.target_uid_validity, uid))
                    .or_insert(0usize) += 1;
            }
        }
        let saved = with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let mut saved = Vec::with_capacity(rows.len());
            for (m, r) in rows.iter().zip(receipts) {
                if let Receipt::Target(uid) | Receipt::UncertainTarget(uid) = r
                    && (destinations[&(&m.target_folder_id, m.target_uid_validity, uid)] != 1
                        || m.target_uid_next.is_some_and(|boundary| *uid < boundary))
                {
                    saved.push(false);
                    continue;
                }
                let p = &m.progress;
                let mut next = p.clone();
                if p.attempt.is_none() || !r.apply(&mut next) {
                    saved.push(false);
                    continue;
                }
                let changed = tx.prepare_cached(SAVE_RECEIPT)?.execute(params![
                    next.step.name(),
                    next.receipt_uid,
                    next.remote_id,
                    next.change_key,
                    m.message_id,
                    p.batch_id,
                    p.attempt,
                    p.step.name(),
                    p.position,
                    p.account_id,
                    p.source_id,
                    m.uid,
                    m.folder_id,
                    m.target_folder_id,
                    m.uid_validity,
                    m.target_uid_validity,
                ])?;
                saved.push(changed == 1);
            }
            tx.commit()?;
            Ok(saved)
        })?;
        for ((m, r), accepted) in rows.iter_mut().zip(receipts).zip(&saved) {
            if *accepted {
                r.apply(&mut m.progress);
            }
        }
        Ok(saved)
    }
}

pub(in crate::storage) const HANDOFF: &str = "INSERT INTO message_move_resolutions(message_id,batch_id,account_id,mailbox_source_id,
          folder_id,uid_validity,uid,target_folder_id,target_uid_validity,target_uid_next,
          method,step,attempt_id,position_version,receipt_uid,receipt_remote_id,receipt_change_key,
          reason,state,updated_at,checked_version)
         SELECT v.message_id,v.batch_id,v.account_id,v.mailbox_source_id,v.folder_id,v.uid_validity,
          v.uid,v.target_folder_id,v.target_uid_validity,v.target_uid_next,v.method,v.step,v.attempt_id,
          v.position_version,v.receipt_uid,v.receipt_remote_id,v.receipt_change_key,?1,?2,?3,1
         FROM message_moves v JOIN messages m ON m.id=v.message_id JOIN accounts a ON a.id=v.account_id
         WHERE v.message_id=?4 AND v.batch_id=?5 AND v.attempt_id IS ?6 AND v.step=?7
           AND v.position_version=?8 AND coalesce((SELECT position_version FROM message_versions WHERE message_id=m.id),0)=?8 AND v.account_id=?9
           AND v.mailbox_source_id=?10 AND a.mailbox_source_id=?10 AND m.mailbox_source_id=?10
           AND v.target_folder_id=?11 AND v.folder_id=?12 AND v.uid_validity=?13 AND v.uid=?14
           AND m.folder_id=v.folder_id AND m.uid=v.uid AND m.uid_validity=v.uid_validity";

/// The insert trigger detaches the row, consumes the matching execution and
/// updates its batch. Do not infer disappearance from a connection failure.
pub(in crate::storage) fn handoff(
    tx: &Transaction<'_>,
    m: &PendingMove,
    reason: &str,
    pending: bool,
    source_gone: bool,
) -> Result<bool, AppError> {
    let p = &m.progress;
    let stamp = timestamp(Utc::now());
    let changed = tx.prepare_cached(HANDOFF)?.execute(params![
        reason,
        if pending { "pending" } else { "unresolved" },
        stamp,
        m.message_id,
        p.batch_id,
        p.attempt,
        p.step.name(),
        p.position,
        p.account_id,
        p.source_id,
        m.target_folder_id,
        m.folder_id,
        m.uid_validity,
        m.uid,
    ])?;
    if changed == 0 {
        return Ok(false);
    }
    detach_body(tx, &m.message_id)?;
    tx.prepare_cached(
        "UPDATE folders SET unread_count=MAX(0,unread_count-1)
        WHERE id=?1 AND synced_at<>'' AND EXISTS(SELECT 1 FROM messages WHERE id=?2 AND is_read=0)",
    )?
    .execute(params![m.target_folder_id, m.message_id])?;
    if source_gone {
        tx.prepare_cached("UPDATE messages SET remote_state='deleted', updated_at=?2 WHERE id=?1 AND remote_state='present'")?
            .execute(params![m.message_id,stamp])?;
    }
    search_index::refresh_message(tx, &m.message_id)?;
    Ok(true)
}

/// A position transition retires the old download, even if no isolation
/// was necessary. A local rebuild still owns a recoverable MIME reference.
/// A new move can beat deferred recovery of a pre-0091 pinned original.
/// Leave that unregistered task unreadable until the sweep checks its bytes.
pub(super) fn detach_body(tx: &Transaction<'_>, id: &str) -> Result<(), AppError> {
    tx.execute(
        "UPDATE messages SET body_failure=NULL, body_state=CASE
          WHEN EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=?1) THEN 'missing'
          WHEN body_retention='pinned'
            AND EXISTS(SELECT 1 FROM storage_perf_state WHERE id=1 AND legacy_fetching_swept=0)
            AND NOT EXISTS(SELECT 1 FROM body_inflight WHERE message_id=?1) THEN 'fetching'
          WHEN EXISTS(SELECT 1 FROM body_inflight WHERE message_id=?1 AND rebuilding=1)
            AND EXISTS(SELECT 1 FROM message_bodies WHERE message_id=?1 AND raw_size>0
                       AND (messages.body_retention<>'pinned' OR is_partial=0)) THEN 'ready'
          ELSE 'missing' END
        WHERE id=?1 AND body_state='fetching' AND body_retention<>'authoritative'",
        [id],
    )?;
    tx.execute("DELETE FROM body_inflight WHERE message_id=?1", [id])?;
    Ok(())
}
