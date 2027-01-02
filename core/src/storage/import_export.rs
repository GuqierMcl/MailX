//! Local `.eml` / mbox batch import and lossless export.
//!
//! Import stores the complete original MIME, deduplicates by SHA-256 inside the
//! local container, and records a batch so the whole import can be undone.
//! Export hands back the exact stored bytes; it never re-renders a message.

use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use super::bodies::{StoredBlob, retire_blob_hashes};
use super::folders::has_virtual_mirror_attr;
use super::{Storage, encode, folder_seq, search_index};
use crate::error::{AppError, ErrorCode};
use crate::mail::render::{Rendered, SANITIZER_VERSION, preview};
use crate::mail::{FolderOrigin, PROXY_GENERATION};
use crate::sync::headers::MessageRecord;

/// What one imported message turned into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalImportOutcome {
    Imported,
    /// The same raw MIME is already stored in the local container.
    Duplicate,
}

/// One message of a folder export, in list order.
#[derive(Clone, Debug)]
pub(crate) struct LocalExportRow {
    pub(crate) message_id: String,
    pub(crate) blob: StoredBlob,
    pub(crate) position_version: i64,
    pub(crate) content_version: i64,
    pub(crate) from_address: String,
    pub(crate) received_at: String,
}

/// Lightweight metadata for one message considered by folder export or backup.
/// Raw MIME bodies are never loaded into this struct.
#[derive(Clone, Debug)]
pub(crate) struct FolderExportCandidate {
    pub(crate) message_id: String,
    pub(crate) from_address: String,
    pub(crate) received_at: String,
    pub(crate) failure: Option<crate::mail::BodyFailureCode>,
    pub(crate) position_version: i64,
    pub(crate) content_version: i64,
}

/// Validated folder metadata and ordered message candidates for export/backup.
#[derive(Clone, Debug)]
pub(crate) struct FolderExportData {
    pub(crate) folder_id: String,
    pub(crate) name: String,
    pub(crate) rows: Vec<FolderExportCandidate>,
}

impl Storage {
    /// Opens an import batch into a user-created local folder. Returns the
    /// batch id and the folder's account/source for the caller's inserts.
    pub(crate) fn start_local_import(
        &mut self,
        folder_id: &str,
    ) -> Result<(String, String, String), AppError> {
        let tx = self.db.transaction()?;
        let folder: Option<(String, String, String, bool)> = tx
            .query_row(
                "SELECT account_id, mailbox_source_id, role, selectable
                 FROM folders WHERE id = ?1 AND move_retention=0 AND origin = 'local'",
                [folder_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((account_id, mailbox_source_id, role, selectable)) = folder else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if !selectable || role != "other" {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let batch_id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO import_batches (id, account_id, folder_id, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                batch_id,
                account_id,
                folder_id,
                chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            ],
        )?;
        tx.commit()?;
        Ok((batch_id, account_id, mailbox_source_id))
    }

    /// Stores one message of an import batch. The blob must already be on disk
    /// (fsync first); `message_id` and `rendered` come from rendering `raw`
    /// under that id. A duplicate SHA-256 in the same local container writes
    /// nothing and reports `Duplicate`.
    pub(crate) fn import_local_message(
        &mut self,
        batch_id: &str,
        folder_id: &str,
        blob: &StoredBlob,
        message_id: &str,
        record: &MessageRecord,
        rendered: &Rendered,
    ) -> Result<LocalImportOutcome, AppError> {
        let tx = self.db.transaction()?;
        let batch: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT account_id, folder_id, undone_at FROM import_batches WHERE id = ?1",
                [batch_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((account_id, batch_folder, undone_at)) = batch else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if batch_folder != folder_id || undone_at.is_some() {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let duplicate: bool = tx.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM message_bodies b
                JOIN messages m ON m.id = b.message_id
                JOIN folders f ON f.id = m.folder_id
                WHERE b.raw_sha256 = ?1 AND f.origin = 'local' AND f.account_id = ?2
            )",
            params![blob.sha256, account_id],
            |row| row.get(0),
        )?;
        if duplicate {
            tx.commit()?;
            return Ok(LocalImportOutcome::Duplicate);
        }

        let message_id = message_id.to_owned();
        let timestamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let uid = folder_seq::allocate_next(&tx, folder_id, PROXY_GENERATION)?;
        let size = i64::try_from(blob.size).map_err(|_| AppError::new(ErrorCode::Internal))?;
        let list_unsubscribe = record
            .list_unsubscribe
            .clone()
            .or_else(|| rendered.list_unsubscribe.clone());
        let list_unsubscribe_post =
            record.list_unsubscribe_post.unwrap_or(false) || rendered.list_unsubscribe_post;
        tx.execute(
            "INSERT INTO messages (
                id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                message_id_header, subject, from_name, from_address, to_addresses, cc_addresses,
                reply_to_addresses, received_at, sent_at, size, is_read, is_flagged, flags,
                has_attachment, remote_state, updated_at, original_message_id, sent_identity_policy,
                in_reply_to, references_header, body_state, preview_state, preview,
                sync_link_state, body_retention, import_batch_id, detected_category, is_code_candidate,
                list_unsubscribe)
             VALUES (?1, ?2, 'local', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                1, 0, '[]', ?16, 'present', ?17, ?18, '', ?19, ?20, 'ready', 'ready', ?21,
                'local_only', 'authoritative', ?22, ?23, ?24, ?25)",
            params![
                message_id,
                account_id,
                folder_id,
                PROXY_GENERATION.get(),
                uid,
                record.message_id_header,
                record.subject,
                record.from_name,
                record.from_address,
                encode(&record.to_addresses)?,
                encode(&record.cc_addresses)?,
                encode(&record.reply_to_addresses)?,
                record.received_at,
                record.sent_at,
                size,
                rendered.parts.iter().any(|part| !part.is_inline),
                timestamp,
                record.original_message_id,
                record.in_reply_to,
                record.references_header,
                preview(rendered.plain_text.as_deref()),
                batch_id,
                record.detected_category.as_db_str(),
                record.is_code_candidate,
                list_unsubscribe,
            ],
        )?;
        super::messages::upsert_unsubscribe_post(&tx, &message_id, Some(list_unsubscribe_post))?;
        super::conversations::sync_message_thread_refs_in_tx(
            &tx,
            &account_id,
            &message_id,
            record.message_id_header.as_deref(),
            record.in_reply_to.as_deref(),
            record.references_header.as_deref(),
        )?;
        tx.execute(
            "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, plain_text,
                sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                message_id,
                blob.sha256,
                size,
                rendered.plain_text,
                rendered.sanitized_html,
                SANITIZER_VERSION,
                encode(&rendered.links)?,
                rendered.remote_images_blocked,
                rendered.truncated,
                timestamp,
            ],
        )?;
        {
            let mut parts = tx.prepare(
                "INSERT INTO message_parts (message_id, part_index, content_id, filename, mime_type, size, is_inline)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for part in &rendered.parts {
                parts.execute(params![
                    message_id,
                    i64::try_from(part.part_index)
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                    part.content_id,
                    part.filename,
                    part.mime_type,
                    i64::try_from(part.size).map_err(|_| AppError::new(ErrorCode::Internal))?,
                    part.is_inline,
                ])?;
            }
        }
        search_index::refresh_message(&tx, &message_id)?;
        tx.execute(
            "UPDATE folders SET total_count = total_count + 1, synced_at = ?2 WHERE id = ?1",
            params![folder_id, timestamp],
        )?;
        tx.commit()?;
        Ok(LocalImportOutcome::Imported)
    }

    /// Records how a finished batch went; the batch row stays for its history.
    pub(crate) fn finish_local_import(
        &mut self,
        batch_id: &str,
        total: u32,
        imported: u32,
        duplicates: u32,
        failed: u32,
    ) -> Result<(), AppError> {
        let changed = self.db.execute(
            "UPDATE import_batches
             SET total_count = ?2, imported_count = ?3, duplicate_count = ?4, failed_count = ?5,
                 finished_at = ?6
             WHERE id = ?1 AND finished_at IS NULL",
            params![
                batch_id,
                total,
                imported,
                duplicates,
                failed,
                chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            ],
        )?;
        if changed != 1 {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        Ok(())
    }

    /// Deletes every message a batch imported and retires the blobs nothing
    /// else references. Returns how many messages were removed.
    pub(crate) fn undo_import_batch(&mut self, batch_id: &str) -> Result<u32, AppError> {
        let tx = self.db.transaction()?;
        let batch: Option<(String, Option<String>, String)> = tx
            .query_row(
                "SELECT folder_id, undone_at, account_id FROM import_batches WHERE id = ?1",
                [batch_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((folder_id, undone_at, _account_id)) = batch else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if undone_at.is_some() {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let (count, unread): (u32, u32) = tx.query_row(
            "SELECT COUNT(*), COALESCE(SUM(is_read = 0), 0)
             FROM messages WHERE import_batch_id = ?1",
            [batch_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let hashes: Vec<String> = {
            let mut statement = tx.prepare(
                "SELECT b.raw_sha256 FROM message_bodies b
                 JOIN messages m ON m.id = b.message_id
                 WHERE m.import_batch_id = ?1",
            )?;
            statement
                .query_map([batch_id], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        tx.execute(
            "DELETE FROM messages WHERE import_batch_id = ?1",
            [batch_id],
        )?;
        let timestamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        for hash in hashes {
            let referenced: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM message_bodies WHERE raw_sha256 = ?1)",
                [&hash],
                |row| row.get(0),
            )?;
            if !referenced {
                retire_blob_hashes(&tx, [hash.as_str()], "import_undo", &timestamp)?;
            }
        }
        if count > 0 {
            tx.execute(
                "UPDATE folders
                 SET total_count = MAX(0, total_count - ?2), unread_count = MAX(0, unread_count - ?3)
                 WHERE id = ?1",
                params![folder_id, count, unread],
            )?;
        }
        tx.execute(
            "UPDATE import_batches SET undone_at = ?2 WHERE id = ?1",
            params![batch_id, timestamp],
        )?;
        tx.commit()?;
        Ok(count)
    }

    /// The stored raw MIME of a message whose body is complete.
    pub(crate) fn export_message_blob(&self, email_id: &str) -> Result<StoredBlob, AppError> {
        self.db
            .query_row(
                "SELECT b.raw_sha256, b.raw_size FROM message_bodies b
                 JOIN messages m ON m.id = b.message_id
                 WHERE m.id = ?1 AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.body_state = 'ready' AND b.is_partial = 0
                   AND m.id NOT IN (SELECT message_id FROM message_content_pending) AND m.remote_state='present'
                   AND NOT EXISTS(SELECT 1 FROM message_deletions d WHERE d.message_id=m.id)",
                [email_id],
                |row| {
                    let size: i64 = row.get(1)?;
                    Ok(StoredBlob {
                        sha256: row.get(0)?,
                        size: u64::try_from(size)
                            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, size))?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::BodyNotCached))
    }

    /// A local folder's messages in list order, ready to become mboxrd.
    pub(crate) fn export_local_folder_rows(
        &self,
        folder_id: &str,
    ) -> Result<Vec<LocalExportRow>, AppError> {
        let exists: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM folders WHERE id = ?1 AND move_retention=0 AND origin = 'local')",
            [folder_id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let mut statement = self.db.prepare(
            "SELECT m.id, b.raw_sha256, b.raw_size, m.from_address, m.received_at, coalesce(mv.position_version,0),coalesce(mv.content_version,0)
             FROM messages m LEFT JOIN message_versions mv ON mv.message_id=m.id JOIN message_bodies b ON b.message_id = m.id
             WHERE m.folder_id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.body_state = 'ready' AND b.is_partial = 0
               AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id)
               AND m.id NOT IN (SELECT message_id FROM message_content_pending)
             ORDER BY m.received_at, m.uid",
        )?;
        let rows = statement
            .query_map([folder_id], |row| {
                let size: i64 = row.get(2)?;
                Ok(LocalExportRow {
                    message_id: row.get(0)?,
                    position_version: row.get(5)?,
                    content_version: row.get(6)?,
                    blob: StoredBlob {
                        sha256: row.get(1)?,
                        size: u64::try_from(size)
                            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(2, size))?,
                    },
                    from_address: row.get(3)?,
                    received_at: row.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Validates any selectable non-virtual folder (local or remote) and
    /// returns only its display name for suggesting a save-dialog filename.
    pub(crate) fn export_any_folder_name(&self, folder_id: &str) -> Result<String, AppError> {
        let row: Option<(String, bool, String)> = self
            .db
            .query_row(
                "SELECT f.name, f.selectable, f.attributes
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1 AND f.move_retention=0",
                [folder_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((name, selectable, attributes)) = row else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if !selectable || has_virtual_mirror_attr(&attributes) {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        Ok(name)
    }

    /// All complete messages of a selectable non-virtual folder (local or remote)
    /// in list order, ready to stream as mboxrd without fetching from the network.
    pub(crate) fn export_folder_ready_rows(
        &self,
        folder_id: &str,
    ) -> Result<(String, Vec<LocalExportRow>), AppError> {
        let row: Option<(String, bool, String)> = self
            .db
            .query_row(
                "SELECT f.name, f.selectable, f.attributes
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1 AND f.move_retention=0",
                [folder_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((name, selectable, attributes)) = row else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if !selectable || has_virtual_mirror_attr(&attributes) {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let mut statement = self.db.prepare(
            "SELECT m.id, b.raw_sha256, b.raw_size, m.from_address, m.received_at, coalesce(mv.position_version,0),coalesce(mv.content_version,0)
             FROM messages m LEFT JOIN message_versions mv ON mv.message_id=m.id JOIN message_bodies b ON b.message_id = m.id
             WHERE m.folder_id = ?1
               AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
               AND m.body_state = 'ready'
               AND b.is_partial = 0
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
               AND m.id NOT IN (SELECT message_id FROM message_content_pending)
             ORDER BY m.received_at, m.uid",
        )?;
        let rows = statement
            .query_map([folder_id], |row| {
                let size: i64 = row.get(2)?;
                Ok(LocalExportRow {
                    message_id: row.get(0)?,
                    position_version: row.get(5)?,
                    content_version: row.get(6)?,
                    blob: StoredBlob {
                        sha256: row.get(1)?,
                        size: u64::try_from(size)
                            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(2, size))?,
                    },
                    from_address: row.get(3)?,
                    received_at: row.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok((name, rows))
    }

    /// Validates a folder (local or remote) for `.mbox` export and collects
    /// lightweight per-message metadata in list order.
    pub(crate) fn prepare_folder_export_data(
        &self,
        folder_id: &str,
    ) -> Result<FolderExportData, AppError> {
        self.load_folder_transfer_data(folder_id, false)
    }

    /// Validates a remote (non-local-container) folder for backup into a new
    /// local folder and collects lightweight per-message metadata in list order.
    pub(crate) fn prepare_folder_backup_data(
        &self,
        folder_id: &str,
    ) -> Result<FolderExportData, AppError> {
        self.load_folder_transfer_data(folder_id, true)
    }

    fn load_folder_transfer_data(
        &self,
        folder_id: &str,
        for_backup: bool,
    ) -> Result<FolderExportData, AppError> {
        let row: Option<(String, String, String, bool, String)> = self
            .db
            .query_row(
                "SELECT f.account_id, f.name, f.origin, f.selectable, f.attributes
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1 AND f.move_retention=0",
                [folder_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((account_id, name, origin_raw, selectable, attributes)) = row else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if !selectable || has_virtual_mirror_attr(&attributes) {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let origin = FolderOrigin::from_db_str(&origin_raw)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        let backend = self.account_backend(&account_id)?;
        if for_backup
            && (origin == FolderOrigin::Local
                || backend.backend == crate::accounts::backend::MailBackend::Local)
        {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        use crate::mail::BodyFailureCode;
        let source: String = self.db.query_row(
            "SELECT mailbox_source_id FROM folders WHERE id=?1",
            [folder_id],
            |r| r.get(0),
        )?;
        let mut statement = self.db.prepare_cached(
            "SELECT m.id,m.from_address,m.received_at,
                CASE WHEN m.body_state='failed' THEN m.body_failure END,m.sync_link_state,
                coalesce(mv.position_version,0),coalesce(mv.content_version,0)
             FROM messages m LEFT JOIN message_versions mv ON mv.message_id=m.id WHERE m.folder_id=?1 AND m.remote_state='present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id=m.id)
               AND (NOT ?2 OR NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id=m.id))
             ORDER BY m.received_at,m.uid",
        )?;
        let mut rows = statement
            .query_map(params![folder_id, for_backup], |row| {
                let failure = row
                    .get::<_, Option<String>>(3)?
                    .as_deref()
                    .and_then(BodyFailureCode::from_db_str)
                    .filter(|c| !c.is_retryable());
                let local = row.get::<_, String>(4)? == "local_only";
                Ok(FolderExportCandidate {
                    message_id: row.get(0)?,
                    from_address: row.get(1)?,
                    received_at: row.get(2)?,
                    failure: failure.or(local.then_some(BodyFailureCode::Corrupt)),
                    position_version: row.get(5)?,
                    content_version: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for chunk in rows.chunks_mut(256) {
            let ids = chunk
                .iter()
                .map(|r| r.message_id.as_str())
                .collect::<Vec<_>>();
            let planned = super::originals::plans(&self.db, &account_id, &source, &ids)?;
            for row in chunk {
                row.failure = match planned.get(&row.message_id) {
                    None => Some(BodyFailureCode::Stale),
                    Some(p) if p.local.is_some() => None,
                    Some(p) => row.failure.or(p.failure),
                };
            }
        }
        Ok(FolderExportData {
            folder_id: folder_id.to_owned(),
            name,
            rows,
        })
    }

    pub(crate) fn put_blob(&self, raw: &[u8]) -> Result<StoredBlob, AppError> {
        self.blobs.put(raw)
    }

    /// The display name of a local folder, for export file names.
    pub(crate) fn export_folder_name(&self, folder_id: &str) -> Result<String, AppError> {
        self.db
            .query_row(
                "SELECT name FROM folders WHERE id = ?1 AND move_retention=0 AND origin = 'local'",
                [folder_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))
    }

    pub(crate) fn read_blob(&self, blob: &StoredBlob) -> Result<Vec<u8>, AppError> {
        self.blobs.read(blob)
    }
}
