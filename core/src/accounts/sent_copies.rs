//! Durable IMAP filing attempts on messages already accepted by SMTP.
#[cfg(test)]
mod tests;
use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use super::AccountService;
use crate::{
    AppError, ErrorCode, OutboxItem,
    send::clock::{parse_stamp, stamp},
    storage::bodies::{BlobStore, StoredBlob},
};

pub(crate) struct CopyJob {
    pub id: String,
    pub message_id: String,
    pub accepted_at: DateTime<Utc>,
    pub attempt: u32,
    pub search_first: bool,
    pub blobs: BlobStore,
    pub snapshot: Option<StoredBlob>,
}

pub(crate) enum NextCopy {
    Job(Box<CopyJob>),
    Wait(Option<DateTime<Utc>>),
}

pub(crate) enum CopyResult {
    Written(Option<(u32, u32)>),
    Retry(&'static str, DateTime<Utc>),
    Failed(&'static str),
}

impl AccountService {
    pub(crate) fn claim_sent_copy(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
    ) -> Result<NextCopy, AppError> {
        let db = self.storage.db.transaction()?;
        let next: Option<(String, Option<String>)> = db
            .query_row(
                "SELECT id, copy_next_attempt_at FROM outbox
             WHERE account_id=?1 AND state='accepted' AND copy_status='pending'
             ORDER BY copy_next_attempt_at, accepted_at, id LIMIT 1",
                [account_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((id, due)) = next else {
            return Ok(NextCopy::Wait(None));
        };
        if let Some(at) = due.as_deref().and_then(parse_stamp)
            && at > now
        {
            return Ok(NextCopy::Wait(Some(at)));
        }
        // Persist this before APPEND: a crash during this attempt makes
        // every subsequent attempt search the frozen target first.
        let (message_id, accepted_at, attempt, hash, size): (String, String, u32, Option<String>, Option<i64>) = db.query_row(
            "UPDATE outbox SET copy_attempts=copy_attempts+1
             WHERE id=?1 RETURNING message_id, accepted_at, copy_attempts, snapshot_hash, snapshot_size",
            [&id], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?))
        )?;
        let accepted_at = parse_stamp(&accepted_at)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        db.commit()?;
        Ok(NextCopy::Job(Box::new(CopyJob {
            id,
            message_id,
            accepted_at,
            attempt,
            search_first: attempt > 1 || due.is_some(),
            blobs: self.storage.blobs.clone(),
            snapshot: hash
                .zip(size.and_then(|size| size.try_into().ok()))
                .map(|(sha256, size)| StoredBlob { sha256, size }),
        })))
    }

    /// Recheck by frozen id and source. A same-named replacement can never qualify.
    pub(crate) fn sent_copy_target(
        &self,
        id: &str,
        observed_validity: Option<u32>,
    ) -> Result<Result<String, &'static str>, AppError> {
        let row = self.storage.db.query_row(
            "SELECT o.copy_folder_id, a.mail_backend='imapSmtp' AND o.copy_source_id IS a.mailbox_source_id,
                    f.remote_name, o.copy_remote_name, o.copy_target_uid_validity,
                    COALESCE(NULLIF(f.uid_validity,0), NULLIF(c.uid_validity,0))
             FROM outbox o JOIN accounts a ON a.id=o.account_id
             LEFT JOIN folders f ON f.id=o.copy_folder_id AND f.account_id=a.id
                 AND f.mailbox_source_id=o.copy_source_id AND f.selectable=1 AND f.role NOT IN ('trash','junk')
             LEFT JOIN folder_sync_cursors c ON c.folder_id=f.id
             WHERE o.id=?1 AND o.state='accepted' AND o.copy_status='pending'",
            [id], |row| Ok((row.get::<_,Option<String>>(0)?,row.get::<_,bool>(1)?,
                row.get::<_,Option<String>>(2)?,row.get::<_,Option<String>>(3)?,
                row.get::<_,Option<u32>>(4)?,row.get::<_,Option<u32>>(5)?))
        ).optional()?;
        let Some((folder_id, same_source, name, frozen_name, frozen_validity, cached_validity)) =
            row
        else {
            return Ok(Err("folderUnavailable"));
        };
        if !same_source {
            return Ok(Err("sourceChanged"));
        }
        if folder_id.is_none() {
            return Ok(Err("noFolder"));
        }
        let Some(name) = name else {
            return Ok(Err("folderUnavailable"));
        };
        let generation = frozen_validity.or(cached_validity).or(observed_validity);
        if frozen_name.as_ref().is_some_and(|frozen| frozen != &name)
            || cached_validity.is_some_and(|v| Some(v) != generation)
            || observed_validity.is_some_and(|v| Some(v) != generation)
        {
            return Ok(Err("folderUnavailable"));
        }
        if frozen_name.is_none() || frozen_validity != generation {
            self.storage.db.execute(
                "UPDATE outbox SET copy_remote_name=?2, copy_target_uid_validity=?3 WHERE id=?1",
                params![id, name, generation],
            )?;
        }
        Ok(Ok(name))
    }

    pub(crate) fn finish_sent_copy(
        &self,
        id: &str,
        attempt: u32,
        result: CopyResult,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        let (status, error, next, uid) = match result {
            CopyResult::Written(uid) => ("written", None, None, uid),
            CopyResult::Retry(reason, at) => ("pending", Some(reason), Some(stamp(at)), None),
            CopyResult::Failed(reason) => ("failed", Some(reason), None, None),
        };
        let (validity, uid) = uid.unzip();
        let changed = self.storage.db.execute(
            "UPDATE outbox SET copy_status=?3,copy_error=?4,copy_next_attempt_at=?5,
                copy_uid_validity=?6,copy_uid=?7,updated_at=?8,
                snapshot_hash=CASE WHEN ?3='written' AND deleted_locally_at IS NOT NULL THEN NULL ELSE snapshot_hash END,
                snapshot_size=CASE WHEN ?3='written' AND deleted_locally_at IS NOT NULL THEN NULL ELSE snapshot_size END,
                snapshot_released_at=CASE WHEN ?3='written' AND deleted_locally_at IS NOT NULL THEN ?8 ELSE snapshot_released_at END
             WHERE id=?1 AND copy_attempts=?2 AND state='accepted' AND copy_status='pending'",
            params![id,attempt,status,error,next,validity,uid,stamp(now)]
        )?;
        Ok(changed != 0)
    }

    pub(crate) fn retry_sent_copy(
        &self,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<OutboxItem, AppError> {
        let item = self.outbox_read(id)?;
        let db = self.storage.db.unchecked_transaction()?;
        let changed = db.execute(
            "UPDATE outbox SET copy_status='pending',copy_error=NULL,copy_next_attempt_at=?2,
             copy_attempts=0,updated_at=?2,
             copy_folder_id=COALESCE(copy_folder_id,(SELECT f.id FROM folders f
                JOIN accounts a ON a.id=f.account_id AND a.mailbox_source_id=f.mailbox_source_id
                WHERE f.account_id=outbox.account_id AND f.mailbox_source_id=outbox.copy_source_id
                    AND f.role='sent' AND f.selectable=1 ORDER BY f.id LIMIT 1))
             WHERE id=?1 AND state='accepted' AND copy_status='failed'",
            params![item.id, stamp(now)],
        )?;
        if changed == 0 {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        crate::storage::Storage::freeze_copy_mailbox(&db, id)?;
        db.commit()?;
        self.outbox_read(id)
    }
}
