//! Bounded repair of cached Sent identities, independent of provider names.
use super::*;

impl Storage {
    /// Revisit cached identities after visibility or folder roles change, even
    /// when no new headers are downloaded. Sync calls this only after applying
    /// known removals (or an unchanged STATUS permits skipping the full round).
    pub(crate) fn reconcile_sent_folder(
        &mut self,
        account: &str,
        source: &str,
        folder: &str,
    ) -> Result<Option<usize>, AppError> {
        let tx = self.db.transaction()?;
        if !current_folder(&tx, account, source, folder)? {
            return Ok(None);
        }
        let matched =
            super::super::outbox::reconcile_sent_copies(&tx, account, Some(folder), &now())?;
        tx.commit()?;
        Ok(Some(matched))
    }

    /// Startup also repairs standard identities cached before reconciliation
    /// existed. Provider headers are refreshed by sync when they are missing.
    pub(crate) fn reconcile_cached_sent_copies(&mut self) -> Result<(), AppError> {
        for account in self.account_ids()? {
            let tx = self.db.transaction()?;
            super::super::outbox::reconcile_sent_copies(&tx, &account, None, &now())?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Includes previously cached mail outside the normal sync window. The
    /// policy stamp makes completion durable and allows future policy upgrades.
    pub(crate) fn sent_identity_refresh_uids(
        &self,
        account: &str,
        source: &str,
        folder: &str,
        policy: &str,
    ) -> Result<Vec<u32>, AppError> {
        let already_done: bool = self
            .db
            .prepare_cached(
                "SELECT COALESCE(sent_identity_policy_done, '') = ?2
                 FROM folder_sync_cursors WHERE folder_id = ?1",
            )?
            .query_row(params![folder, policy], |row| row.get(0))
            .optional()?
            .unwrap_or(false);
        if already_done {
            return Ok(Vec::new());
        }
        let mut query = self.db.prepare_cached(
            "SELECT m.uid FROM messages m INDEXED BY messages_by_folder
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
               AND f.mailbox_source_id = m.mailbox_source_id
             WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2 AND m.folder_id = ?3
               AND f.selectable = 1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
               AND m.sent_identity_policy <> ?4
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
             ORDER BY m.uid DESC LIMIT 200",
        )?;
        let uids: Vec<u32> = query
            .query_map(params![account, source, folder, policy], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if uids.is_empty() && !self.is_read_only() {
            // Only stamp completion when no present row in this folder has an older
            // policy — including rows currently hidden by `message_deletions` that
            // could still return on Undo Delete.
            let any_pending_including_deleted: bool = self
                .db
                .prepare_cached(
                    "SELECT EXISTS (
                         SELECT 1 FROM messages m INDEXED BY messages_by_folder
                         WHERE m.folder_id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                           AND m.account_id = ?2 AND m.mailbox_source_id = ?3
                           AND m.sent_identity_policy <> ?4
                     )",
                )?
                .query_row(params![folder, account, source, policy], |row| row.get(0))?;
            if !any_pending_including_deleted {
                let _ = self
                    .db
                    .prepare_cached(
                        "UPDATE folder_sync_cursors SET sent_identity_policy_done = ?2 WHERE folder_id = ?1",
                    )?
                    .execute(params![folder, policy]);
            }
        }
        Ok(uids)
    }

    /// A successful UID FETCH is authoritative only for the requested UIDs.
    /// Refresh identity fields without overwriting local flags, previews, body
    /// caches or server dates. Never resurrect messages removed during I/O.
    pub(crate) fn store_sent_identity_batch(
        &mut self,
        target: &SyncTarget,
        records: &[MessageRecord],
        requested: &[u32],
        policy: &str,
    ) -> Result<Option<usize>, AppError> {
        let tx = self.db.transaction()?;
        if !current_target(&tx, target)? {
            return Ok(None);
        }
        let timestamp = now();
        let mut changed = 0;
        let overlapping =
            super::super::folders::account_uses_overlapping_label_folders(&tx, &target.account_id)?;
        let grouping = super::label_groups::Snapshot::capture(
            &tx,
            target,
            overlapping,
            requested.iter().copied(),
            records,
            std::iter::empty(),
        )?;
        for uid in requested {
            if let Some(record) = records.iter().find(|record| record.uid == *uid) {
                if record.sent_identity_policy != policy {
                    return Err(AppError::new(ErrorCode::Internal));
                }
                let updated = tx
                    .prepare_cached(
                        "UPDATE messages SET message_id_header = ?4, original_message_id = ?5,
                         sent_identity_policy = ?6, in_reply_to = ?7, references_header = ?8
                         WHERE folder_id = ?1 AND uid_validity = ?2 AND uid = ?3 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)",
                    )?
                    .execute(params![
                        target.folder_id,
                        target.uid_validity,
                        uid,
                        record.message_id_header,
                        record.original_message_id,
                        policy,
                        record.in_reply_to,
                        record.references_header
                    ])?;
                if updated > 0
                    && let Some(msg_id) = tx
                        .prepare_cached(
                            "SELECT id FROM messages WHERE folder_id = ?1 AND uid_validity = ?2 AND uid = ?3",
                        )?
                        .query_row(params![target.folder_id, target.uid_validity, uid], |r| {
                            r.get::<_, String>(0)
                        })
                        .optional()?
                {
                    if let Some(value) = &record.provider_identity {
                        super::provider::observe(&tx, target, &msg_id, value, true)?;
                    }
                    super::super::conversations::sync_message_thread_refs_in_tx(
                        &tx,
                        &target.account_id,
                        &msg_id,
                        record.message_id_header.as_deref(),
                        record.in_reply_to.as_deref(),
                        record.references_header.as_deref(),
                    )?;
                }
            } else {
                changed += tx.execute(
                    "UPDATE messages SET remote_state = 'deleted', updated_at = ?4
                     WHERE folder_id = ?1 AND uid_validity = ?2 AND uid = ?3 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)",
                    params![target.folder_id, target.uid_validity, uid, timestamp],
                )?;
                super::super::search_index::refresh_by_uid(
                    &tx,
                    &target.folder_id,
                    target.uid_validity,
                    *uid,
                )?;
            }
        }
        if let Some(grouping) = grouping {
            grouping.finish(&tx, target)?;
        }
        changed += super::super::outbox::reconcile_sent_copies(
            &tx,
            &target.account_id,
            Some(&target.folder_id),
            &timestamp,
        )?;
        tx.commit()?;
        self.thread_stored(&target.folder_id, target.uid_validity, requested);
        Ok(Some(changed))
    }
}
