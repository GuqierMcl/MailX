//! A move journal is already the result of a transition. Replaying the
//! transition, or salvaging only part of its evidence, can repeat remote work.
use super::{AppError, Connection, unrecoverable_error};
use crate::storage::moves::journal::Step;

pub(super) struct CopyRequirements {
    can_resume_removal: bool,
}

impl CopyRequirements {
    pub(super) fn for_source(source: &Connection, version: u32) -> Result<Self, AppError> {
        // Before v94, started commands upgrade to 'unknown' and cannot resume.
        let can_resume_removal = version >= 94 && source.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_moves NOT INDEXED WHERE step IN ('copied','marked'))",
            [],
            |row| row.get(0),
        ).map_err(|_| unrecoverable_error())?;
        Ok(Self { can_resume_removal })
    }

    pub(super) fn requires_complete_copy(&self, table: &str) -> bool {
        // move_conflict checks both ends before MarkDeleted or Expunge. Losing
        // the destination or its identity can turn a known conflict into a pass.
        matches!(
            table,
            "message_moves"
                | "message_move_batches"
                | "message_move_resolutions"
                | "move_recovery_copies"
                | "move_content_evidence"
                | "message_versions"
        ) || (self.can_resume_removal
            && matches!(table, "messages" | "message_provider_identities"))
    }
}

// Drive both probes from outstanding work. A resolution's original folders
// may already be gone. Only the isolated message and its batch must survive.
pub(in crate::storage) const INVALID_OWNERS: &str =
    "SELECT EXISTS(SELECT 1 FROM (
        SELECT message_id,batch_id,account_id,mailbox_source_id,folder_id,uid_validity,uid,
               target_folder_id,position_version,0 AS isolated FROM message_moves
        UNION ALL
        SELECT message_id,batch_id,account_id,mailbox_source_id,folder_id,uid_validity,uid,
               target_folder_id,position_version,1 FROM message_move_resolutions
     ) w CROSS JOIN messages m ON m.id=w.message_id
     JOIN accounts a ON a.id=w.account_id
     LEFT JOIN message_move_batches b ON b.batch_id=w.batch_id
     WHERE b.batch_id IS NULL OR b.account_id<>w.account_id OR b.mailbox_source_id<>w.mailbox_source_id
        OR m.account_id<>w.account_id OR m.mailbox_source_id<>w.mailbox_source_id
        OR a.mailbox_source_id<>w.mailbox_source_id
        OR (NOT w.isolated AND (m.folder_id<>w.folder_id OR m.uid<>w.uid OR m.uid_validity<>w.uid_validity
            OR w.position_version<>coalesce((SELECT position_version FROM message_versions WHERE message_id=w.message_id),0)
            OR w.folder_id=w.target_folder_id OR EXISTS(SELECT 1 FROM folders f
                WHERE f.id IN (w.folder_id,w.target_folder_id)
                  AND (f.account_id<>w.account_id OR f.mailbox_source_id<>w.mailbox_source_id))))
        OR (w.isolated AND (m.sync_link_state<>'detached' OR EXISTS(
            SELECT 1 FROM message_moves v WHERE v.message_id=w.message_id))))";

pub(in crate::storage) const INVALID_COUNTS: &str =
    "SELECT EXISTS(SELECT 1 FROM message_move_batches b
       WHERE executing<>(SELECT count(*) FROM message_moves WHERE batch_id=b.batch_id)
          OR pending<>(SELECT count(*) FROM message_move_resolutions WHERE batch_id=b.batch_id AND state='pending')
          OR unresolved<>(SELECT count(*) FROM message_move_resolutions WHERE batch_id=b.batch_id AND state='unresolved'))";

pub(super) fn validate(db: &Connection) -> Result<(), AppError> {
    for check in [INVALID_OWNERS, INVALID_COUNTS] {
        if db.query_row(check, [], |row| row.get::<_, bool>(0))? {
            return Err(unrecoverable_error());
        }
    }
    // A damaged step must never turn an existing attempt into a fresh command.
    let mut stmt = db.prepare(
        "SELECT step, method IS NOT NULL OR attempt_id IS NOT NULL OR receipt_uid IS NOT NULL
            OR receipt_remote_id IS NOT NULL OR receipt_change_key IS NOT NULL,
            started=1 AND method='copy' AND length(attempt_id)>0
            AND receipt_uid BETWEEN 1 AND 4294967295 AND target_uid_validity BETWEEN 0 AND 4294967295
            AND (target_uid_next IS NULL OR receipt_uid>=target_uid_next)
         FROM message_moves UNION ALL SELECT step, 0, 1 FROM message_move_resolutions",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let step = Step::parse(
            row.get_ref(0)?
                .as_str()
                .map_err(|_| unrecoverable_error())?,
        )
        .map_err(|_| unrecoverable_error())?;
        if (step == Step::Unsent && row.get::<_, bool>(1)?)
            || (matches!(step, Step::Copied | Step::Marked)
                && row.get::<_, Option<bool>>(2)? != Some(true))
        {
            return Err(unrecoverable_error());
        }
    }
    Ok(())
}
