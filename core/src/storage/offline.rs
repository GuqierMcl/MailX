//! Per-folder offline body downloads: candidate selection, status snapshots,
//! storage accounting, and explicit cache clearing.
//!
//! The pending queue is derived from message state (never a separate task
//! table), so a restart, network loss, or crash resumes naturally from what is
//! still missing locally.

use rusqlite::{Connection, OptionalExtension, params};

use super::Storage;
use super::bodies::{BodyIdentity, current as body_identity_current, retire_blob_hashes};
use crate::{
    AppError, ErrorCode,
    mail::{
        BodyFailureCode, Folder, FolderOfflineEstimate, FolderOfflineStorage, FolderOrigin,
        OfflineFailureCount, OfflineStorageSummary,
    },
    storage::folders::{has_virtual_mirror_attr, read_remote_folder},
};

/// A remote folder that can take part in offline downloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OfflineFolderSpec {
    pub folder_id: String,
    pub account_id: String,
    pub keep_offline: bool,
    pub sync_paused: bool,
}

/// Aggregated local state of one folder's messages for offline download.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OfflineFolderMetrics {
    pub done: u32,
    pub total: u32,
    pub failed: u32,
    pub bytes: u64,
    pub estimated_bytes: u64,
    pub failure_reasons: Vec<OfflineFailureCount>,
}

/// One folder's scoped message rows, matching the definition of offline
/// readiness: linked, present, not pending deletion, with a complete body.
const SCOPED_MESSAGES_CTE: &str = "
    WITH scoped AS (
      SELECT m.id,
             m.body_state = 'ready' AND COALESCE(b.is_partial, 1) = 0 AS is_done,
             CASE
               WHEN m.body_state = 'failed'
                    AND m.body_failure IN ('tooLarge', 'corrupt', 'stale')
                 THEN m.body_failure
               WHEN m.offline_failure IS NOT NULL THEN m.offline_failure
               ELSE NULL
             END AS skip_code,
             m.body_retention,
             COALESCE(b.raw_size, 0) AS raw_size,
             COALESCE(m.size, 0) AS size
      FROM messages m
      LEFT JOIN message_bodies b ON b.message_id = m.id
      WHERE m.folder_id = ?1 AND m.remote_state = 'present'
        AND m.sync_link_state = 'linked'
        AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
    )";

fn non_negative(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn folder_offline_metrics(
    conn: &Connection,
    folder_id: &str,
) -> Result<OfflineFolderMetrics, AppError> {
    let sql = format!(
        "{SCOPED_MESSAGES_CTE}
         SELECT COUNT(*),
                COALESCE(SUM(CASE WHEN is_done THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN skip_code IS NOT NULL THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN is_done AND body_retention = 'pinned' THEN raw_size ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN NOT is_done AND skip_code IS NULL THEN size ELSE 0 END), 0)
         FROM scoped"
    );
    let (total, done, failed, bytes, estimated_bytes): (i64, i64, i64, i64, i64) =
        conn.query_row(&sql, [folder_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?;
    let reasons_sql = format!(
        "{SCOPED_MESSAGES_CTE}
         SELECT skip_code, COUNT(*) FROM scoped
         WHERE skip_code IS NOT NULL AND skip_code <> ''
         GROUP BY skip_code ORDER BY skip_code"
    );
    let mut stmt = conn.prepare(&reasons_sql)?;
    let rows = stmt.query_map([folder_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    let mut failure_reasons = Vec::new();
    for row in rows {
        let (raw, count) = row?;
        let code = BodyFailureCode::from_db_str(&raw)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        failure_reasons.push(OfflineFailureCount {
            code,
            count: u32::try_from(count).unwrap_or(u32::MAX),
        });
    }
    Ok(OfflineFolderMetrics {
        done: u32::try_from(done).unwrap_or(u32::MAX),
        total: u32::try_from(total).unwrap_or(u32::MAX),
        failed: u32::try_from(failed).unwrap_or(u32::MAX),
        bytes: non_negative(bytes),
        estimated_bytes: non_negative(estimated_bytes),
        failure_reasons,
    })
}

fn is_offline_folder(
    conn: &Connection,
    account_id: &str,
    attributes_json: &str,
) -> Result<bool, AppError> {
    if has_virtual_mirror_attr(attributes_json) {
        return Ok(false);
    }
    Ok(Storage::account_backend_in(conn, account_id)?
        .capabilities
        .supports_on_demand_body)
}

fn folder_spec_row(
    conn: &Connection,
    folder_id: &str,
) -> Result<Option<OfflineFolderSpec>, AppError> {
    let row: Option<(String, String, bool, bool, bool, String, String)> = conn
        .query_row(
            "SELECT f.account_id, f.origin, f.selectable, COALESCE(fp.keep_offline, 0),
                    COALESCE(fp.sync_paused, 0), f.attributes, f.remote_name
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             LEFT JOIN folder_preferences fp ON fp.folder_id = f.id
             WHERE f.id = ?1",
            [folder_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((account_id, origin, selectable, keep_offline, sync_paused, attributes, _remote)) =
        row
    else {
        return Ok(None);
    };
    if FolderOrigin::from_db_str(&origin) != Some(FolderOrigin::Remote)
        || !selectable
        || !is_offline_folder(conn, &account_id, &attributes)?
    {
        return Ok(None);
    }
    Ok(Some(OfflineFolderSpec {
        folder_id: folder_id.to_owned(),
        account_id,
        keep_offline,
        sync_paused,
    }))
}

impl Storage {
    /// A remote folder eligible for offline downloads and its current flags.
    pub(crate) fn offline_folder_spec(
        &self,
        folder_id: &str,
    ) -> Result<Option<OfflineFolderSpec>, AppError> {
        folder_spec_row(&self.db, folder_id)
    }

    /// Remote folders with `keep_offline = 1` for one account (or every account).
    pub(crate) fn offline_keep_folders(
        &self,
        account_id: Option<&str>,
    ) -> Result<Vec<OfflineFolderSpec>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT f.id, f.account_id, COALESCE(fp.keep_offline, 0),
                    COALESCE(fp.sync_paused, 0), f.attributes
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             JOIN folder_preferences fp ON fp.folder_id = f.id
             WHERE f.origin = 'remote' AND f.selectable = 1
               AND fp.keep_offline = 1
               AND (?1 IS NULL OR f.account_id = ?1)
             ORDER BY f.account_id, (f.role = 'inbox') DESC, f.name, f.id",
        )?;
        let rows: Vec<(String, String, bool, bool, String)> = stmt
            .query_map([account_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut folders = Vec::new();
        for (folder_id, account_id, keep_offline, sync_paused, attributes) in rows {
            if !is_offline_folder(&self.db, &account_id, &attributes)? {
                continue;
            }
            folders.push(OfflineFolderSpec {
                folder_id,
                account_id,
                keep_offline,
                sync_paused,
            });
        }
        Ok(folders)
    }

    /// Folders that should have a visible offline status: kept offline, or
    /// holding bodies pinned by an offline download (including one-shot runs).
    pub(crate) fn offline_visible_folders(
        &self,
        account_id: Option<&str>,
    ) -> Result<Vec<OfflineFolderSpec>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT f.id, f.account_id, COALESCE(fp.keep_offline, 0),
                    COALESCE(fp.sync_paused, 0), f.attributes
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             LEFT JOIN folder_preferences fp ON fp.folder_id = f.id
             WHERE f.origin = 'remote' AND f.selectable = 1
               AND (?1 IS NULL OR f.account_id = ?1)
               AND (
                 COALESCE(fp.keep_offline, 0) = 1
                 OR EXISTS (
                   SELECT 1 FROM messages m
                   JOIN message_bodies b ON b.message_id = m.id
                   WHERE m.folder_id = f.id AND m.body_retention = 'pinned'
                     AND m.body_state = 'ready' AND b.is_partial = 0
                 )
                 OR EXISTS (
                   SELECT 1 FROM messages m
                   WHERE m.folder_id = f.id AND m.offline_failure IS NOT NULL
                 )
               )
             ORDER BY f.account_id, (f.role = 'inbox') DESC, f.name, f.id",
        )?;
        let rows: Vec<(String, String, bool, bool, String)> = stmt
            .query_map([account_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut folders = Vec::new();
        for (folder_id, account_id, keep_offline, sync_paused, attributes) in rows {
            let supported = is_offline_folder(&self.db, &account_id, &attributes)?;
            if keep_offline && !supported {
                continue;
            }
            folders.push(OfflineFolderSpec {
                folder_id,
                account_id,
                keep_offline: keep_offline && supported,
                sync_paused,
            });
        }
        Ok(folders)
    }

    /// Accounts that have any folder marked `keep_offline`.
    pub(crate) fn offline_accounts_with_keep_folders(&self) -> Result<Vec<String>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT DISTINCT f.account_id FROM folder_preferences fp
             JOIN folders f ON f.id = fp.folder_id
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             WHERE f.origin = 'remote' AND f.selectable = 1 AND fp.keep_offline = 1
             ORDER BY f.account_id",
        )?;
        Ok(stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<_, _>>()?)
    }

    pub(crate) fn offline_folder_metrics(
        &self,
        folder_id: &str,
    ) -> Result<OfflineFolderMetrics, AppError> {
        folder_offline_metrics(&self.db, folder_id)
    }

    /// Pending messages for one folder, newest first. Permanently skipped
    /// messages (oversized / corrupt / stale) are excluded so they never loop.
    pub(crate) fn offline_pending_candidates(
        &self,
        folder_id: &str,
        limit: u32,
    ) -> Result<Vec<String>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT m.id FROM messages m
             LEFT JOIN message_bodies b ON b.message_id = m.id
             WHERE m.folder_id = ?1 AND m.remote_state = 'present'
               AND m.sync_link_state = 'linked'
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
               AND NOT (
                 m.body_state = 'ready' AND COALESCE(b.is_partial, 1) = 0
                 AND m.body_retention IN ('pinned', 'authoritative')
               )
               AND NOT (
                 m.body_state = 'failed'
                 AND m.body_failure IN ('tooLarge', 'corrupt', 'stale')
               )
               AND m.offline_failure IS NULL
             ORDER BY m.received_at DESC, m.id DESC
             LIMIT ?2",
        )?;
        Ok(stmt
            .query_map(params![folder_id, i64::from(limit)], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<_, _>>()?)
    }

    /// Pre-download estimate for one folder.
    pub(crate) fn offline_estimate(
        &self,
        folder_id: &str,
        disk_free_bytes: Option<u64>,
    ) -> Result<FolderOfflineEstimate, AppError> {
        let row: Option<(String, bool, bool, String)> = self
            .db
            .query_row(
                "SELECT f.account_id, COALESCE(fp.keep_offline, 0),
                        COALESCE(fp.sync_paused, 0), f.attributes
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 LEFT JOIN folder_preferences fp ON fp.folder_id = f.id
                 WHERE f.id = ?1 AND f.origin = 'remote' AND f.selectable = 1",
                [folder_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((account_id, keep_offline, _sync_paused, attributes)) = row else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if has_virtual_mirror_attr(&attributes)
            || !self
                .account_backend(&account_id)?
                .capabilities
                .supports_on_demand_body
        {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let metrics = folder_offline_metrics(&self.db, folder_id)?;
        let supports_backfill = self
            .account_backend(&account_id)?
            .capabilities
            .supports_backfill;
        let history_complete = if !supports_backfill {
            true
        } else {
            // Proxy backends (EWS / Graph) store no `uid_validity` on the
            // folder, so completeness is read from the cursor alone.
            self.db.query_row(
                "SELECT EXISTS(
                   SELECT 1 FROM folder_sync_cursors c
                   WHERE c.folder_id = ?1 AND c.history_complete = 1
                     AND c.window_capped = 0
                 )",
                [folder_id],
                |row| row.get::<_, bool>(0),
            )?
        };
        let pending = metrics
            .total
            .saturating_sub(metrics.done)
            .saturating_sub(metrics.failed);
        Ok(FolderOfflineEstimate {
            folder_id: folder_id.to_owned(),
            account_id,
            keep_offline,
            total: metrics.total,
            ready: metrics.done,
            pending,
            failed: metrics.failed,
            estimated_bytes: metrics.estimated_bytes,
            disk_free_bytes,
            history_complete,
        })
    }

    /// Offline cache usage across folders (only bodies pinned for offline use).
    pub(crate) fn offline_storage_summary(&self) -> Result<OfflineStorageSummary, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT f.id, f.account_id, f.name, a.display_name, COALESCE(fp.keep_offline, 0),
                    COALESCE((SELECT SUM(COALESCE(b.raw_size, 0))
                      FROM messages m
                      JOIN message_bodies b ON b.message_id = m.id
                      WHERE m.folder_id = f.id AND m.body_retention = 'pinned'
                        AND m.body_state = 'ready' AND b.is_partial = 0), 0),
                    COALESCE((SELECT COUNT(*)
                      FROM messages m
                      JOIN message_bodies b ON b.message_id = m.id
                      WHERE m.folder_id = f.id AND m.body_retention = 'pinned'
                        AND m.body_state = 'ready' AND b.is_partial = 0), 0)
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             LEFT JOIN folder_preferences fp ON fp.folder_id = f.id
             WHERE f.origin = 'remote' AND f.selectable = 1
               AND (
                 COALESCE(fp.keep_offline, 0) = 1
                 OR EXISTS (
                   SELECT 1 FROM messages m
                   JOIN message_bodies b ON b.message_id = m.id
                   WHERE m.folder_id = f.id AND m.body_retention = 'pinned'
                     AND m.body_state = 'ready' AND b.is_partial = 0
                 )
               )
             ORDER BY 6 DESC, f.name, f.id",
        )?;
        let rows: Vec<(String, String, String, String, bool, i64, i64)> = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut total_bytes = 0u64;
        let mut total_messages = 0u32;
        let mut folders = Vec::with_capacity(rows.len());
        for (folder_id, account_id, folder_name, account_name, keep_offline, bytes, count) in rows {
            let bytes = non_negative(bytes);
            let count = u32::try_from(count).unwrap_or(u32::MAX);
            total_bytes = total_bytes.saturating_add(bytes);
            total_messages = total_messages.saturating_add(count);
            folders.push(FolderOfflineStorage {
                folder_id,
                account_id,
                folder_name,
                account_name,
                keep_offline,
                bytes,
                messages: count,
            });
        }
        Ok(OfflineStorageSummary {
            total_bytes,
            total_messages,
            folders,
        })
    }

    pub(crate) fn offline_accounts_with_pinned(&self) -> Result<Vec<String>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT DISTINCT m.account_id FROM messages m
             JOIN message_bodies b ON b.message_id = m.id
             WHERE m.body_retention = 'pinned' AND m.body_state = 'ready'
               AND b.is_partial = 0
             ORDER BY m.account_id",
        )?;
        Ok(stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Pins a full body for offline use. Permanent failures are cleared.
    pub(crate) fn offline_mark_pinned(&mut self, message_id: &str) -> Result<bool, AppError> {
        let changed = self.db.execute(
            "UPDATE messages SET body_retention = 'pinned', offline_failure = NULL
             WHERE id = ?1 AND body_retention <> 'authoritative' AND body_state = 'ready'
               AND EXISTS (
                 SELECT 1 FROM message_bodies b
                 WHERE b.message_id = messages.id AND b.is_partial = 0
               )",
            [message_id],
        )?;
        Ok(changed > 0)
    }

    /// Records a permanent skip for a partial body whose full upgrade failed.
    /// The readable partial cache stays untouched.
    pub(crate) fn body_offline_skip(
        &mut self,
        identity: &BodyIdentity,
        code: BodyFailureCode,
    ) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        if !body_identity_current(&tx, identity)? {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE messages SET offline_failure = ?2
             WHERE id = ?1 AND body_state = 'ready'
               AND EXISTS (
                 SELECT 1 FROM message_bodies b
                 WHERE b.message_id = messages.id AND b.is_partial = 1
               )",
            params![identity.message_id, code.as_db_str()],
        )? > 0;
        tx.commit()?;
        Ok(changed)
    }

    fn clear_pinned_rows(
        &mut self,
        select_scope_sql: &str,
        update_scope_sql: &str,
        scope_params: &[&dyn rusqlite::ToSql],
        reason: &str,
        timestamp: &str,
        reset_folder_preferences: Option<&str>,
    ) -> Result<(u64, u32), AppError> {
        let tx = self.db.transaction()?;
        let query = format!(
            "SELECT m.id, b.raw_sha256, COALESCE(b.raw_size, 0)
             FROM messages m
             LEFT JOIN message_bodies b ON b.message_id = m.id
             WHERE {select_scope_sql} AND m.body_retention = 'pinned'"
        );
        let rows: Vec<(String, Option<String>, i64)> = {
            let mut stmt = tx.prepare(&query)?;
            stmt.query_map(scope_params, |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<_, _>>()?
        };
        let mut hashes: Vec<String> = Vec::new();
        let mut bytes = 0u64;
        for (message_id, hash, size) in &rows {
            if let Some(hash) = hash {
                hashes.push(hash.clone());
                bytes = bytes.saturating_add(non_negative(*size));
                tx.execute(
                    "DELETE FROM message_parts WHERE message_id = ?1",
                    [message_id],
                )?;
                tx.execute(
                    "DELETE FROM message_bodies WHERE message_id = ?1",
                    [message_id],
                )?;
            }
            tx.execute(
                "UPDATE messages
                 SET body_retention = 'cache',
                     body_state = CASE WHEN body_state = 'ready' THEN 'missing' ELSE body_state END,
                     body_failure = NULL,
                     offline_failure = NULL
                 WHERE id = ?1",
                [message_id],
            )?;
            super::search_index::refresh_message(&tx, message_id)?;
        }
        if !hashes.is_empty() {
            retire_blob_hashes(&tx, hashes.iter().map(String::as_str), reason, timestamp)?;
        }
        // Clear a permanent skip marker on partial bodies too, so a later
        // explicit offline run may retry the full upgrade.
        tx.execute(
            &format!("UPDATE messages SET offline_failure = NULL WHERE {update_scope_sql}"),
            scope_params,
        )?;
        if let Some(folder_id) = reset_folder_preferences {
            tx.execute(
                "UPDATE folder_preferences SET keep_offline = 0, updated_at = ?2
                 WHERE folder_id = ?1 AND keep_offline = 1",
                params![folder_id, timestamp],
            )?;
            tx.execute(
                "DELETE FROM folder_preferences
                 WHERE folder_id = ?1 AND pinned_position IS NULL AND pinned_alias IS NULL
                   AND hidden = 0 AND sync_paused = 0 AND sort_order IS NULL AND keep_offline = 0",
                [folder_id],
            )?;
        } else {
            tx.execute(
                "UPDATE folder_preferences SET keep_offline = 0, updated_at = ?1
                 WHERE keep_offline = 1",
                [timestamp],
            )?;
            tx.execute(
                "DELETE FROM folder_preferences
                 WHERE pinned_position IS NULL AND pinned_alias IS NULL
                   AND hidden = 0 AND sync_paused = 0 AND sort_order IS NULL AND keep_offline = 0",
                [],
            )?;
        }
        tx.commit()?;
        Ok((bytes, u32::try_from(rows.len()).unwrap_or(u32::MAX)))
    }

    /// Clears one folder's offline cache (pinned bodies), retires their blobs,
    /// and turns off `keep_offline` for the folder so it is not immediately
    /// downloaded again.
    pub(crate) fn offline_clear_folder(&mut self, folder_id: &str) -> Result<Folder, AppError> {
        let row: Option<(String, String, String)> = self
            .db
            .query_row(
                "SELECT f.account_id, f.origin, f.mailbox_source_id
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1",
                [folder_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((account_id, origin, _source)) = row else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let backend_row = self.account_backend(&account_id)?;
        let backend = backend_row.backend;
        let imap_host = if backend == crate::accounts::backend::MailBackend::ImapSmtp {
            super::folders::imap_host_for_account(&self.db, &account_id)?
        } else {
            None
        };
        let timestamp = now();
        self.clear_pinned_rows(
            "m.folder_id = ?1",
            "folder_id = ?1",
            &[&folder_id],
            "offline_cache_cleared",
            &timestamp,
            Some(folder_id),
        )?;
        if FolderOrigin::from_db_str(&origin) == Some(FolderOrigin::Local) {
            return super::local::read_local_folder(&self.db, folder_id);
        }
        read_remote_folder(&self.db, folder_id, backend, imap_host.as_deref())
    }

    /// Clears every pinned offline body across all folders and turns off
    /// `keep_offline` everywhere. Returns the number of cleared bytes/messages.
    pub(crate) fn offline_clear_all(&mut self) -> Result<(u64, u32), AppError> {
        let timestamp = now();
        self.clear_pinned_rows(
            "1 = 1",
            "1 = 1",
            &[],
            "offline_cache_cleared_all",
            &timestamp,
            None,
        )
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl Storage {
    /// Available space on the volume that holds the local data directory.
    pub(crate) fn available_disk_space(&self) -> Option<u64> {
        let root = self.blobs.root_path();
        let target = root.parent().unwrap_or(root);
        fs2::available_space(target).ok()
    }
}
