//! Bookkeeping for local drafts mirrored into the account's server Drafts
//! folder (docs/architecture/sending.md section 7).
//!
//! The triggers in migration 0086 keep `draft_server_copies` pending whenever
//! a draft changes, so the worker only has to look at rows that still differ
//! from what the server holds. Existing drafts are queued only when the user
//! turns the opt-in switch on.

use rusqlite::{OptionalExtension, params};

use super::Storage;
use crate::AppError;

/// One draft whose server copy may need work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DraftMirrorJob {
    pub draft_id: String,
    pub account_id: String,
    /// Latest local revision to mirror; `None` once the draft is gone.
    pub desired_revision: Option<u32>,
    pub synced_revision: Option<u32>,
    /// Message-ID of the current server copy, with angle brackets.
    pub message_id: Option<String>,
    pub uid_validity: Option<u32>,
    pub uid: Option<u32>,
    pub copy_account_id: Option<String>,
    pub copy_mailbox_source_id: Option<String>,
    pub copy_remote_name: Option<String>,
    pub pending_delete_message_id: Option<String>,
    pub pending_delete_uid_validity: Option<u32>,
    pub pending_delete_uid: Option<u32>,
    pub pending_delete_account_id: Option<String>,
    pub pending_delete_mailbox_source_id: Option<String>,
    pub pending_delete_remote_name: Option<String>,
    pub attempts: u32,
    pub last_error: Option<String>,
}

/// The account's Drafts folder as IMAP knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DraftMirrorFolder {
    pub remote_name: String,
    pub mailbox_source_id: String,
}

const JOB_COLUMNS: &str = "draft_id, account_id, desired_revision, synced_revision, message_id,
    uid_validity, uid, copy_account_id, copy_mailbox_source_id, copy_remote_name,
    pending_delete_message_id, pending_delete_uid_validity, pending_delete_uid,
    pending_delete_account_id, pending_delete_mailbox_source_id, pending_delete_remote_name,
    attempts, last_error";

fn job_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DraftMirrorJob> {
    Ok(DraftMirrorJob {
        draft_id: row.get(0)?,
        account_id: row.get(1)?,
        desired_revision: optional_u32(row, 2)?,
        synced_revision: optional_u32(row, 3)?,
        message_id: row.get(4)?,
        uid_validity: optional_u32(row, 5)?,
        uid: optional_u32(row, 6)?,
        copy_account_id: row.get(7)?,
        copy_mailbox_source_id: row.get(8)?,
        copy_remote_name: row.get(9)?,
        pending_delete_message_id: row.get(10)?,
        pending_delete_uid_validity: optional_u32(row, 11)?,
        pending_delete_uid: optional_u32(row, 12)?,
        pending_delete_account_id: row.get(13)?,
        pending_delete_mailbox_source_id: row.get(14)?,
        pending_delete_remote_name: row.get(15)?,
        attempts: u32::try_from(row.get::<_, i64>(16)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        last_error: row.get(17)?,
    })
}

impl Storage {
    /// Rows whose server copy is behind the local draft and whose retry time
    /// has come. Oldest changes first. `blocked` rows wait for a draft or
    /// account change (the triggers put them back to `pending`).
    pub(crate) fn draft_mirror_due(
        &self,
        now: &str,
        limit: u32,
    ) -> Result<Vec<DraftMirrorJob>, AppError> {
        let sql = format!(
            "SELECT {JOB_COLUMNS} FROM draft_server_copies
             WHERE state IN ('pending', 'failed')
               AND (next_attempt_at IS NULL OR next_attempt_at <= ?1)
             ORDER BY updated_at ASC, draft_id ASC
             LIMIT ?2"
        );
        let mut statement = self.db.prepare(&sql)?;
        let rows = statement
            .query_map(params![now, i64::from(limit)], job_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// One row by draft id, after an earlier step changed it.
    pub(crate) fn draft_mirror_job(
        &self,
        draft_id: &str,
    ) -> Result<Option<DraftMirrorJob>, AppError> {
        let sql = format!("SELECT {JOB_COLUMNS} FROM draft_server_copies WHERE draft_id = ?1");
        self.db
            .query_row(&sql, [draft_id], job_from_row)
            .optional()
            .map_err(AppError::from)
    }

    /// Records the copy that now represents `revision`, together with the
    /// account, mailbox source and folder that hold it. A previous copy with
    /// another Message-ID or another location is queued for deletion; the row
    /// stays pending until that deletion succeeds, and also while a newer
    /// revision is already due.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draft_mirror_mark_synced(
        &mut self,
        draft_id: &str,
        account_id: &str,
        mailbox_source_id: &str,
        remote_name: &str,
        revision: u32,
        message_id: &str,
        uid_validity: Option<u32>,
        uid: Option<u32>,
        now: &str,
    ) -> Result<(), AppError> {
        let Some(current) = self.draft_mirror_job(draft_id)? else {
            return Ok(());
        };
        let previous = current.message_id.as_deref();
        let moved = previous.is_some_and(|old| {
            old != message_id
                || current.copy_account_id.as_deref() != Some(account_id)
                || current.copy_mailbox_source_id.as_deref() != Some(mailbox_source_id)
                || current.copy_remote_name.as_deref() != Some(remote_name)
        });
        // Keep an already queued deletion; a second superseded copy in the
        // same step is not possible because the worker deletes it first.
        let (
            pending_id,
            pending_validity,
            pending_uid,
            pending_account,
            pending_source,
            pending_folder,
        ) = if current.pending_delete_message_id.is_some() || !moved {
            (
                current.pending_delete_message_id.clone(),
                current.pending_delete_uid_validity,
                current.pending_delete_uid,
                current.pending_delete_account_id.clone(),
                current.pending_delete_mailbox_source_id.clone(),
                current.pending_delete_remote_name.clone(),
            )
        } else {
            (
                current.message_id.clone(),
                current.uid_validity,
                current.uid,
                Some(
                    current
                        .copy_account_id
                        .clone()
                        .unwrap_or_else(|| current.account_id.clone()),
                ),
                current.copy_mailbox_source_id.clone(),
                current.copy_remote_name.clone(),
            )
        };
        let has_pending_delete = pending_id.is_some();
        let state = if current.desired_revision == Some(revision) && !has_pending_delete {
            "synced"
        } else {
            "pending"
        };
        self.db.execute(
            "UPDATE draft_server_copies SET
                pending_delete_message_id = ?2,
                pending_delete_uid_validity = ?3,
                pending_delete_uid = ?4,
                pending_delete_account_id = ?5,
                pending_delete_mailbox_source_id = ?6,
                pending_delete_remote_name = ?7,
                synced_revision = ?8,
                message_id = ?9,
                uid_validity = ?10,
                uid = ?11,
                copy_account_id = ?12,
                copy_mailbox_source_id = ?13,
                copy_remote_name = ?14,
                state = ?15,
                attempts = 0, last_error = NULL, next_attempt_at = NULL, updated_at = ?16
             WHERE draft_id = ?1",
            params![
                draft_id,
                pending_id,
                pending_validity.map(i64::from),
                pending_uid.map(i64::from),
                pending_account,
                pending_source,
                pending_folder,
                i64::from(revision),
                message_id,
                uid_validity.map(i64::from),
                uid.map(i64::from),
                account_id,
                mailbox_source_id,
                remote_name,
                state,
                now,
            ],
        )?;
        Ok(())
    }

    /// The superseded copy is gone; the row may become `synced` now.
    pub(crate) fn draft_mirror_clear_pending_delete(
        &mut self,
        draft_id: &str,
        message_id: &str,
        now: &str,
    ) -> Result<(), AppError> {
        self.db.execute(
            "UPDATE draft_server_copies SET
                pending_delete_message_id = NULL, pending_delete_uid_validity = NULL,
                pending_delete_uid = NULL, pending_delete_account_id = NULL,
                pending_delete_mailbox_source_id = NULL, pending_delete_remote_name = NULL,
                state = CASE WHEN desired_revision IS NOT NULL
                    AND desired_revision = synced_revision AND message_id IS NOT NULL
                    THEN 'synced' ELSE 'pending' END,
                updated_at = ?3
             WHERE draft_id = ?1 AND pending_delete_message_id = ?2",
            params![draft_id, message_id, now],
        )?;
        Ok(())
    }

    /// The last attempt failed. A permanent failure (or one that ran out of
    /// attempts) stops retrying until the draft or the account changes; a
    /// transient failure retries after `next_attempt_at`.
    pub(crate) fn draft_mirror_fail(
        &mut self,
        draft_id: &str,
        error: &str,
        attempts: u32,
        permanent: bool,
        next_attempt_at: Option<&str>,
        now: &str,
    ) -> Result<(), AppError> {
        let state = if permanent { "blocked" } else { "failed" };
        self.db.execute(
            "UPDATE draft_server_copies SET state = ?2, attempts = ?3, last_error = ?4,
                    next_attempt_at = ?5, updated_at = ?6
             WHERE draft_id = ?1",
            params![
                draft_id,
                state,
                i64::from(attempts),
                error,
                next_attempt_at,
                now
            ],
        )?;
        Ok(())
    }

    /// Work that cannot run yet (the account has not synced its folders, or
    /// the draft is locked by a send) without counting a failed attempt.
    pub(crate) fn draft_mirror_reschedule(
        &mut self,
        draft_id: &str,
        next_attempt_at: &str,
        now: &str,
    ) -> Result<(), AppError> {
        self.db.execute(
            "UPDATE draft_server_copies SET state = 'pending', next_attempt_at = ?2, updated_at = ?3
             WHERE draft_id = ?1",
            params![draft_id, next_attempt_at, now],
        )?;
        Ok(())
    }

    /// Forgets a draft row only if its desired revision is still the one the
    /// caller decided about. A newer edit that landed meanwhile keeps the row
    /// pending instead of being swallowed by the stale decision.
    pub(crate) fn draft_mirror_remove(
        &mut self,
        draft_id: &str,
        expected_desired_revision: Option<u32>,
    ) -> Result<bool, AppError> {
        let changed = self.db.execute(
            "DELETE FROM draft_server_copies WHERE draft_id = ?1 AND desired_revision IS ?2",
            params![draft_id, expected_desired_revision.map(i64::from)],
        )?;
        Ok(changed > 0)
    }

    /// The current server copy is gone. Clears its identity, and removes the
    /// row when the draft is gone as well; a draft that merely became blank
    /// keeps its row until the worker decides to drop it.
    pub(crate) fn draft_mirror_clear_copy(
        &mut self,
        draft_id: &str,
        message_id: &str,
        now: &str,
    ) -> Result<bool, AppError> {
        self.db.execute(
            "UPDATE draft_server_copies SET
                message_id = NULL, uid_validity = NULL, uid = NULL,
                copy_account_id = NULL, copy_mailbox_source_id = NULL, copy_remote_name = NULL,
                synced_revision = NULL, state = 'pending', attempts = 0, last_error = NULL,
                next_attempt_at = NULL, updated_at = ?3
             WHERE draft_id = ?1 AND message_id = ?2",
            params![draft_id, message_id, now],
        )?;
        let removed = self.db.execute(
            "DELETE FROM draft_server_copies WHERE draft_id = ?1 AND desired_revision IS NULL",
            [draft_id],
        )?;
        Ok(removed > 0)
    }

    /// Queues every existing draft when the user turns the opt-in switch on,
    /// and unblocks rows that had stopped after a failure. Drafts already
    /// queued or synced at the same revision keep their state.
    pub(crate) fn draft_mirror_enqueue_existing(&mut self, now: &str) -> Result<(), AppError> {
        self.db.execute(
            "INSERT OR IGNORE INTO draft_server_copies
                 (draft_id, account_id, desired_revision, state, updated_at)
             SELECT id, account_id, revision, 'pending', ?1 FROM drafts",
            [now],
        )?;
        self.db.execute(
            "UPDATE draft_server_copies
             SET state = 'pending', attempts = 0, last_error = NULL, next_attempt_at = NULL,
                 updated_at = ?1
             WHERE state = 'blocked'",
            [now],
        )?;
        Ok(())
    }

    /// The account's server Drafts folder (IMAP modified UTF-7 name and the
    /// mailbox source it belongs to), if one is available.
    pub(crate) fn draft_mirror_folder(
        &self,
        account_id: &str,
    ) -> Result<Option<DraftMirrorFolder>, AppError> {
        self.db
            .query_row(
                "SELECT f.remote_name, f.mailbox_source_id FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.account_id = ?1 AND f.origin = 'remote' AND f.selectable = 1
                   AND f.role = 'drafts'
                 ORDER BY f.id LIMIT 1",
                [account_id],
                |row| {
                    Ok(DraftMirrorFolder {
                        remote_name: row.get(0)?,
                        mailbox_source_id: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(AppError::from)
    }

    /// Whether the account has synced any remote folder at all. An IMAP
    /// account whose first folder sync has not landed yet gets `Waiting`
    /// instead of being dropped as not applicable.
    pub(crate) fn draft_mirror_has_folders(&self, account_id: &str) -> Result<bool, AppError> {
        let exists: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM folders WHERE account_id = ?1 AND origin = 'remote')",
            [account_id],
            |row| row.get(0),
        )?;
        Ok(exists)
    }
}

fn optional_u32(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<u32>> {
    match row.get::<_, Option<i64>>(index)? {
        Some(value) => u32::try_from(value)
            .map(Some)
            .map_err(|_| rusqlite::Error::InvalidQuery),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests;
