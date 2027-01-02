//! Local-only access to an isolated original. No remote locator, candidate,
//! filesystem path or bytes escape to a host command.
use rusqlite::{Connection, OptionalExtension, params};

use super::{Storage, Utc, timestamp};
use crate::{
    AppError, ErrorCode,
    storage::{
        Flag,
        bodies::{self, StoredBlob},
    },
};

/// Bound to one version of the batch displayed by the caller. The live
/// account and the original must still refer to that batch's mailbox source.
#[derive(Debug, Clone)]
pub(crate) struct RecoveryKey {
    pub account: String,
    pub batch: String,
    pub message: String,
    pub version: i64,
}

pub(in crate::storage) const CURRENT: &str = "SELECT r.state FROM message_move_resolutions r
     JOIN message_move_batches b ON b.batch_id=r.batch_id AND b.account_id=r.account_id
          AND b.mailbox_source_id=r.mailbox_source_id
     JOIN accounts a ON a.id=r.account_id AND a.mailbox_source_id=r.mailbox_source_id
     JOIN messages m ON m.id=r.message_id AND m.account_id=r.account_id
          AND m.mailbox_source_id=r.mailbox_source_id
     WHERE r.account_id=?1 AND r.batch_id=?2 AND r.message_id=?3 AND b.result_version=?4
       AND m.sync_link_state='detached'";

impl RecoveryKey {
    pub(super) fn check(&self, db: &Connection) -> Result<String, AppError> {
        db.prepare_cached(CURRENT)?
            .query_row(
                params![self.account, self.batch, self.message, self.version],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))
    }

    pub(super) fn blob(&self, db: &Connection) -> Result<StoredBlob, AppError> {
        let (blob, partial) = self.local_ref(db)?;
        if partial {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        Ok(blob)
    }

    fn local_ref(&self, db: &Connection) -> Result<(StoredBlob, bool), AppError> {
        self.check(db)?;
        let (sha256, size, partial): (String,i64,bool) = db
            .prepare_cached(
            "SELECT b.raw_sha256,b.raw_size,b.is_partial FROM message_bodies b JOIN messages m ON m.id=b.message_id
             WHERE m.id=?1 AND m.body_state='ready' AND m.id IN (SELECT message_id FROM message_move_resolutions) AND b.raw_size>0",
        )?.query_row([&self.message], |r| Ok((r.get(0)?, r.get(1)?,r.get(2)?))).optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        Ok((
            StoredBlob {
                sha256,
                size: size
                    .try_into()
                    .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?,
            },
            partial,
        ))
    }
}

impl Storage {
    pub(crate) fn move_body_ref(&self, key: &RecoveryKey) -> Result<(StoredBlob, bool), AppError> {
        // ReadServicePool already owns the transaction for this checkout.
        key.local_ref(&self.db)
    }

    #[cfg(test)]
    /// Run off the writer. A subsequent save must match this exact reference
    /// again in the publishing transaction, including after a cache clear.
    pub(crate) fn verified_move_original(
        &self,
        key: &RecoveryKey,
    ) -> Result<(StoredBlob, Vec<u8>), AppError> {
        let blob = key.blob(&self.db)?;
        let bytes = self.blobs.read(&blob)?;
        if key.blob(&self.db)? != blob {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        Ok((blob, bytes))
    }

    /// The normal action command cannot change an isolated message. A recovery
    /// request may only unlink the selected existing item in the viewed batch.
    pub(crate) fn unlink_move_action(
        &mut self,
        key: &RecoveryKey,
        item: &str,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        key.check(&tx)?;
        if tx.execute(
            "DELETE FROM message_action_states WHERE message_id=?1 AND item_key=?2",
            params![key.message, item],
        )? != 1
        {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        finish_change(&tx, key, &timestamp(Utc::now()))?;
        tx.commit()?;
        Ok(())
    }

    /// Explicit single-original clear. Bulk offline cleanup cannot select it.
    pub(crate) fn clear_move_pin(&mut self, key: &RecoveryKey) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        key.check(&tx)?;
        let changed=tx.execute("UPDATE messages SET body_retention='cache',body_state='missing',
            body_failure=NULL,offline_failure=NULL WHERE id=?1 AND id IN (SELECT message_id FROM message_move_resolutions) AND body_retention='pinned'",[&key.message])?;
        if changed == 0 {
            return Ok(false);
        }
        let stamp = timestamp(Utc::now());
        if let Some(hash) = tx
            .query_row(
                "SELECT raw_sha256 FROM message_bodies WHERE message_id=?1",
                [&key.message],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            bodies::retire_blob_hashes(&tx, [hash.as_str()], "move_pin_cleared", &stamp)?;
            tx.execute(
                "DELETE FROM message_parts WHERE message_id=?1",
                [&key.message],
            )?;
            tx.execute(
                "DELETE FROM message_bodies WHERE message_id=?1",
                [&key.message],
            )?;
        }
        finish_change(&tx, key, &stamp)?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn discard_move_flag(
        &mut self,
        key: &RecoveryKey,
        flag: Flag,
        operation: i64,
    ) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        key.check(&tx)?;
        let changed = tx
            .prepare_cached(
                "DELETE FROM flag_changes WHERE message_id=?1 AND flag=?2 AND operation_version=?3
             AND operation_version>0 AND state='pending'",
            )?
            .execute(params![key.message, flag.name(), operation])?;
        if changed == 0 {
            return Ok(false);
        }
        let stamp = timestamp(Utc::now());
        finish_change(&tx, key, &stamp)?;
        tx.commit()?;
        Ok(true)
    }
}

pub(in crate::storage) const LINKED: &str = "SELECT r.account_id,r.batch_id,b.result_version
    FROM message_move_resolutions r JOIN message_move_batches b ON b.batch_id=r.batch_id WHERE r.message_id=?1";

fn linked(tx: &Connection, message: &str) -> Result<Option<RecoveryKey>, AppError> {
    Ok(tx
        .prepare_cached(LINKED)?
        .query_row([message], |r| {
            Ok(RecoveryKey {
                account: r.get(0)?,
                batch: r.get(1)?,
                version: r.get(2)?,
                message: message.to_owned(),
            })
        })
        .optional()?)
}

// A shared organization key can disappear through a catalog change, expiry
// or another device. Walk only the recovery table, never the full mailbox.
pub(in crate::storage) const RELEASE_PAGE: &str = "SELECT message_id FROM message_move_resolutions
    WHERE message_id>?1 ORDER BY message_id LIMIT 8";

impl Storage {
    pub(crate) fn release_unlinked_moves(
        &mut self,
        after: &str,
        budget: std::time::Duration,
    ) -> Result<(Option<String>, Vec<String>), AppError> {
        let started = std::time::Instant::now();
        let tx = self.db.transaction()?;
        let ids = tx
            .prepare_cached(RELEASE_PAGE)?
            .query_map([after], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut next = None;
        let mut changed = Vec::new();
        let stamp = timestamp(Utc::now());
        for id in ids {
            if let Some(key) = linked(&tx, &id)?
                && release_if_unused(&tx, &key, &stamp)?
                && !changed.contains(&key.account)
            {
                changed.push(key.account);
            }
            next = Some(id);
            if started.elapsed() >= budget {
                break;
            }
        }
        tx.commit()?;
        Ok((next, changed))
    }
}

/// Called in the transaction that removed a draft, including after acceptance.
pub(in crate::storage) fn draft_removed(
    tx: &Connection,
    message: &str,
    stamp: &str,
) -> Result<(), AppError> {
    if let Some(key) = linked(tx, message)? {
        finish_change(tx, &key, stamp)?;
    }
    Ok(())
}

fn finish_change(tx: &Connection, key: &RecoveryKey, stamp: &str) -> Result<(), AppError> {
    if !release_if_unused(tx, key, stamp)? {
        tx.execute(
            "UPDATE message_move_batches SET result_version=result_version+1,updated_at=?2
                        WHERE batch_id=?1",
            params![key.batch, stamp],
        )?;
    }
    Ok(())
}

// A missing folder alone is not proof of the state of an individual UID.
// Only a terminal outcome with an invalidated source can lose its last link.
pub(in crate::storage) const RELEASABLE:&str =
    "SELECT m.folder_id,b.raw_sha256 FROM messages m
     LEFT JOIN message_bodies b ON b.message_id=m.id
     WHERE m.id=?1 AND m.remote_state IN ('deleted','stale')
       AND m.body_retention='cache'
       AND EXISTS(SELECT 1 FROM message_move_resolutions r WHERE r.message_id=m.id
          AND r.checked_version=r.evidence_version AND r.reason<>'target_conflict')
       AND NOT EXISTS(SELECT 1 FROM flag_changes WHERE message_id=m.id)
       AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id)
       AND NOT EXISTS(SELECT 1 FROM drafts WHERE source_email_id=m.id)
       AND NOT EXISTS(SELECT 1 FROM message_action_states WHERE message_id=m.id)
       AND NOT EXISTS(SELECT 1 FROM message_archives WHERE account_id=m.account_id
            AND mailbox_source_id=m.mailbox_source_id AND archive_key IN ('i:'||m.id,'m:'||m.message_id_header,(SELECT 'p:gmail_message_id:'||value FROM message_provider_identities WHERE message_id=m.id AND kind='gmail_message_id')))
       AND NOT EXISTS(SELECT 1 FROM message_snoozes WHERE account_id=m.account_id
            AND mailbox_source_id=m.mailbox_source_id AND archive_key IN ('i:'||m.id,'m:'||m.message_id_header,(SELECT 'p:gmail_message_id:'||value FROM message_provider_identities WHERE message_id=m.id AND kind='gmail_message_id')))
       AND NOT EXISTS(SELECT 1 FROM message_set_aside WHERE account_id=m.account_id
            AND mailbox_source_id=m.mailbox_source_id AND archive_key IN ('i:'||m.id,'m:'||m.message_id_header,(SELECT 'p:gmail_message_id:'||value FROM message_provider_identities WHERE message_id=m.id AND kind='gmail_message_id')))
       AND NOT EXISTS(SELECT 1 FROM message_tags WHERE account_id=m.account_id
            AND mailbox_source_id=m.mailbox_source_id AND archive_key IN ('i:'||m.id,'m:'||m.message_id_header,(SELECT 'p:gmail_message_id:'||value FROM message_provider_identities WHERE message_id=m.id AND kind='gmail_message_id')))
       AND NOT EXISTS(SELECT 1 FROM message_category_overrides WHERE account_id=m.account_id
            AND mailbox_source_id=m.mailbox_source_id AND archive_key IN ('i:'||m.id,'m:'||m.message_id_header,(SELECT 'p:gmail_message_id:'||value FROM message_provider_identities WHERE message_id=m.id AND kind='gmail_message_id')))
       AND NOT EXISTS(SELECT 1 FROM message_reply_dismissals WHERE account_id=m.account_id
            AND mailbox_source_id=m.mailbox_source_id AND archive_key IN ('i:'||m.id,'m:'||m.message_id_header,(SELECT 'p:gmail_message_id:'||value FROM message_provider_identities WHERE message_id=m.id AND kind='gmail_message_id')))
       AND NOT EXISTS(SELECT 1 FROM message_reply_watches WHERE account_id=m.account_id
            AND mailbox_source_id=m.mailbox_source_id AND archive_key IN ('i:'||m.id,'m:'||m.message_id_header,(SELECT 'p:gmail_message_id:'||value FROM message_provider_identities WHERE message_id=m.id AND kind='gmail_message_id')))";

pub(in crate::storage) fn release_if_unused(
    tx: &Connection,
    key: &RecoveryKey,
    stamp: &str,
) -> Result<bool, AppError> {
    if key.check(tx)? != "unresolved" {
        return Ok(false);
    }
    let row: Option<(String, Option<String>)> = tx
        .prepare_cached(RELEASABLE)?
        .query_row([&key.message], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((folder, hash)) = row else {
        return Ok(false);
    };
    if let Some(hash) = hash {
        bodies::retire_blob_hashes(tx, [hash.as_str()], "move_closed", stamp)?;
    }
    let changed = tx.execute(
        "UPDATE message_move_batches SET unresolved=unresolved-1, unconfirmed=unconfirmed+1,
             result_version=result_version+1, updated_at=?3
         WHERE batch_id=?1 AND result_version=?2 AND unresolved>0",
        params![key.batch, key.version, stamp],
    )?;
    if changed != 1 {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    // The resolution is a child of the original. Delete both without
    // exposing a usable intermediate row.
    if tx.execute(
        "DELETE FROM messages WHERE id=?1 AND id IN (SELECT message_id FROM message_move_resolutions)",
        [&key.message],
    )? != 1
    {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    remove_empty_retention(tx, &folder)?;
    Ok(true)
}

pub(super) fn remove_empty_retention(tx: &Connection, folder: &str) -> Result<(), AppError> {
    tx.prepare_cached(
        "DELETE FROM folders WHERE id=?1 AND move_retention=1
                       AND NOT EXISTS(SELECT 1 FROM messages WHERE folder_id=?1)",
    )?
    .execute([folder])?;
    Ok(())
}

/// The only way to mint a publication request is to validate the local bytes
/// off the writer or find a committed receipt. Never serialize this token.
#[derive(Clone)]
pub(crate) struct RecoveryCopy {
    key: RecoveryKey,
    target: String,
    request: String,
    verified: Option<StoredBlob>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CopyResult {
    Saved(String),
    Removed,
}

pub(in crate::storage) const COPY_RECEIPT: &str = "SELECT c.copy_id,
    c.account_id=?2 AND c.batch_id=?3 AND c.message_id=?4 AND c.target_folder_id=?5,
    EXISTS(SELECT 1 FROM messages m WHERE m.id=c.copy_id AND m.folder_id=c.target_folder_id
       AND m.mailbox_source_id='local' AND m.remote_state='present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
       AND NOT EXISTS(SELECT 1 FROM message_deletions d WHERE d.message_id=m.id))
    FROM move_recovery_copies c JOIN accounts a ON a.id=c.account_id AND a.mailbox_source_id=c.mailbox_source_id
    WHERE c.request_id=?1";

impl RecoveryCopy {
    fn replay(&self, db: &Connection) -> Result<Option<CopyResult>, AppError> {
        let key = &self.key;
        let receipt: Option<(String, bool, bool)> = db
            .prepare_cached(COPY_RECEIPT)?
            .query_row(
                params![
                    self.request,
                    key.account,
                    key.batch,
                    key.message,
                    self.target
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        match receipt {
            None => Ok(None),
            Some((_, false, _)) => Err(AppError::new(ErrorCode::NotFound)),
            Some((id, true, true)) => Ok(Some(CopyResult::Saved(id))),
            Some((_, true, false)) => Ok(Some(CopyResult::Removed)),
        }
    }
}

impl Storage {
    /// Read pool only. A retry is allowed to outlive both the original and its batch.
    pub(crate) fn prepare_recovery_copy(
        &self,
        key: RecoveryKey,
        target: &str,
        request: &str,
    ) -> Result<RecoveryCopy, AppError> {
        let request = uuid::Uuid::parse_str(request)
            .map_err(|_| AppError::new(ErrorCode::Validation))?
            .to_string();
        let mut copy = RecoveryCopy {
            key,
            target: target.to_owned(),
            request,
            verified: None,
        };
        if copy.replay(&self.db)?.is_none() {
            let blob = copy.key.blob(&self.db)?;
            self.blobs.verify_durable(&blob)?;
            copy.verified = Some(blob);
        }
        Ok(copy)
    }

    pub(crate) fn commit_recovery_copy(
        &mut self,
        copy: &RecoveryCopy,
    ) -> Result<CopyResult, AppError> {
        use crate::storage::{local, with_durable_synchronous_mut};
        with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if let Some(result) = copy.replay(&tx)? {
                return Ok(result);
            }
            let key = &copy.key;
            let blob = key.blob(&tx)?;
            self.blobs.require_live(&blob)?;
            if Some(&blob) != copy.verified.as_ref() {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            let account = local::resolve_local_copy_target(&tx, &copy.target)?;
            if Self::local_container_account(&tx)?.as_deref() != Some(account.as_str()) {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            let stamp = timestamp(Utc::now());
            let new_id =
                local::publish_local_copy(&tx, &account, &copy.target, &key.message, &stamp)?;
            tx.execute("UPDATE folders SET total_count=total_count+1,
                unread_count=unread_count+(SELECT is_read=0 FROM messages WHERE id=?2),synced_at=?3 WHERE id=?1",
                params![copy.target,new_id,stamp])?;
            let n = tx.execute("INSERT INTO move_recovery_copies(request_id,account_id,mailbox_source_id,batch_id,message_id,target_folder_id,copy_id)
                SELECT ?1,account_id,mailbox_source_id,batch_id,message_id,?2,?3 FROM message_move_resolutions WHERE message_id=?4",
                params![copy.request,copy.target,new_id,key.message])?;
            if n != 1 {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            tx.commit()?;
            Ok(CopyResult::Saved(new_id))
        })
    }
}
