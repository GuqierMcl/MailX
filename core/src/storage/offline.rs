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
        FolderRole, OfflineFailureCount, OfflineStorageSummary,
    },
    storage::folders::{has_virtual_mirror_attr, read_remote_folder},
};

/// Whether a folder participates via an explicit per-folder offline request or
/// via the global `OfflineWindow` rule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum OfflineFolderScope {
    /// Explicit `keep_offline` or one-shot download: pins every message
    /// (`body_retention = 'pinned'`), no date cutoff.
    #[default]
    Explicit,
    /// Global `OfflineWindow` only: keeps `body_retention = 'cache'`
    /// (`is_partial = 0`), optional UTC millisecond RFC 3339 cutoff.
    Window { cutoff_after: Option<String> },
}

/// A remote folder that can take part in offline downloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OfflineFolderSpec {
    pub folder_id: String,
    pub account_id: String,
    pub role: FolderRole,
    pub keep_offline: bool,
    pub sync_paused: bool,
    pub eligible_for_window: bool,
    pub scope: OfflineFolderScope,
}

impl OfflineFolderSpec {
    pub(crate) fn is_window_only(&self) -> bool {
        matches!(self.scope, OfflineFolderScope::Window { .. })
    }

    pub(crate) fn pin(&self) -> bool {
        matches!(self.scope, OfflineFolderScope::Explicit)
    }

    pub(crate) fn cutoff_after(&self) -> Option<&str> {
        match &self.scope {
            OfflineFolderScope::Explicit => None,
            OfflineFolderScope::Window { cutoff_after } => cutoff_after.as_deref(),
        }
    }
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
/// `?1` is `folder_id`, `?2` is optional `cutoff_after` (UTC RFC 3339 millis).
const SCOPED_MESSAGES_CTE: &str = "
    WITH scoped AS (
      SELECT m.id,
             m.body_state = 'ready' AND COALESCE(b.is_partial, 1) = 0 AS is_done,
             CASE
               WHEN m.body_state = 'failed'
                    AND m.body_failure IN ('tooLarge', 'corrupt', 'stale', 'parse')
                 THEN m.body_failure
               WHEN m.offline_failure IS NOT NULL THEN m.offline_failure
               ELSE NULL
             END AS skip_code,
             m.body_retention,
             COALESCE(b.raw_size, 0) AS raw_size,
             COALESCE(m.size, 0) AS size
      FROM messages m
      LEFT JOIN message_bodies b ON b.message_id = m.id
      WHERE m.folder_id = ?1 AND m.remote_state = 'present' AND m.hidden = 0
        AND m.sync_link_state = 'linked'
        AND (?2 IS NULL OR m.received_at >= ?2)
        AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
    )";

fn non_negative(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn folder_offline_metrics(
    conn: &Connection,
    folder_id: &str,
    cutoff_after: Option<&str>,
    require_pinned: bool,
) -> Result<OfflineFolderMetrics, AppError> {
    let sql = format!(
        "{SCOPED_MESSAGES_CTE}
         SELECT COUNT(*),
                COALESCE(SUM(CASE WHEN is_done THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN skip_code IS NOT NULL THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN is_done AND (?3 = 0 OR body_retention = 'pinned') THEN raw_size ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN NOT is_done AND skip_code IS NULL THEN size ELSE 0 END), 0)
         FROM scoped"
    );
    let pin_flag = i32::from(require_pinned);
    let (total, done, failed, bytes, estimated_bytes): (i64, i64, i64, i64, i64) =
        conn.query_row(&sql, params![folder_id, cutoff_after, pin_flag], |row| {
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
    let rows = stmt.query_map(params![folder_id, cutoff_after], |row| {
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

fn parse_folder_role(raw: &str) -> FolderRole {
    FolderRole::from_db_str(raw).unwrap_or(FolderRole::Other)
}

fn role_eligible_for_window(role: FolderRole) -> bool {
    !matches!(role, FolderRole::Junk | FolderRole::Trash)
}

fn folder_spec_row(
    conn: &Connection,
    folder_id: &str,
) -> Result<Option<OfflineFolderSpec>, AppError> {
    let row: Option<(String, String, bool, bool, bool, String, String)> = conn
        .query_row(
            "SELECT f.account_id, f.origin, f.selectable, COALESCE(fp.keep_offline, 0),
                    COALESCE(fp.sync_paused, 0), f.attributes, f.role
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
    let Some((account_id, origin, selectable, keep_offline, sync_paused, attributes, raw_role)) =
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
    let role = parse_folder_role(&raw_role);
    Ok(Some(OfflineFolderSpec {
        folder_id: folder_id.to_owned(),
        account_id,
        role,
        keep_offline,
        sync_paused,
        eligible_for_window: role_eligible_for_window(role),
        scope: OfflineFolderScope::Explicit,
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
                    COALESCE(fp.sync_paused, 0), f.attributes, f.role
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             JOIN folder_preferences fp ON fp.folder_id = f.id
             WHERE f.origin = 'remote' AND f.selectable = 1
               AND fp.keep_offline = 1
               AND (?1 IS NULL OR f.account_id = ?1)
             ORDER BY f.account_id, (f.role = 'inbox') DESC, f.name, f.id",
        )?;
        let rows: Vec<(String, String, bool, bool, String, String)> = stmt
            .query_map([account_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut folders = Vec::new();
        for (folder_id, account_id, keep_offline, sync_paused, attributes, raw_role) in rows {
            if !is_offline_folder(&self.db, &account_id, &attributes)? {
                continue;
            }
            let role = parse_folder_role(&raw_role);
            folders.push(OfflineFolderSpec {
                folder_id,
                account_id,
                role,
                keep_offline,
                sync_paused,
                eligible_for_window: role_eligible_for_window(role),
                scope: OfflineFolderScope::Explicit,
            });
        }
        Ok(folders)
    }

    /// Regular remote folders eligible for global `OfflineWindow` downloads,
    /// ordered Inbox first, then Sent, then name.
    pub(crate) fn offline_window_folders(
        &self,
        account_id: Option<&str>,
        cutoff_after: Option<&str>,
    ) -> Result<Vec<OfflineFolderSpec>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT f.id, f.account_id, COALESCE(fp.keep_offline, 0),
                    COALESCE(fp.sync_paused, 0), f.attributes, f.role
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             LEFT JOIN folder_preferences fp ON fp.folder_id = f.id
             WHERE f.origin = 'remote' AND f.selectable = 1
               AND COALESCE(fp.sync_paused, 0) = 0
               AND f.role NOT IN ('junk', 'trash')
               AND (?1 IS NULL OR f.account_id = ?1)
             ORDER BY f.account_id, (f.role = 'inbox') DESC, (f.role = 'sent') DESC, f.name, f.id",
        )?;
        let rows: Vec<(String, String, bool, bool, String, String)> = stmt
            .query_map([account_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut folders = Vec::new();
        for (folder_id, account_id, keep_offline, sync_paused, attributes, raw_role) in rows {
            if !is_offline_folder(&self.db, &account_id, &attributes)? {
                continue;
            }
            let role = parse_folder_role(&raw_role);
            folders.push(OfflineFolderSpec {
                folder_id,
                account_id,
                role,
                keep_offline,
                sync_paused,
                eligible_for_window: true,
                scope: OfflineFolderScope::Window {
                    cutoff_after: cutoff_after.map(str::to_owned),
                },
            });
        }
        Ok(folders)
    }

    /// Single-pass grouped SQL returning only window-only folders with pending work.
    pub(crate) fn offline_window_active_metrics(
        &self,
        account_id: Option<&str>,
        cutoff_after: Option<&str>,
    ) -> Result<Vec<(OfflineFolderSpec, OfflineFolderMetrics)>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT f.id, f.account_id, f.attributes, f.role,
                    COUNT(*) AS total,
                    COALESCE(SUM(CASE WHEN m.body_state = 'ready' AND COALESCE(b.is_partial, 1) = 0 THEN 1 ELSE 0 END), 0) AS done,
                    COALESCE(SUM(CASE WHEN (m.body_state = 'failed' AND m.body_failure IN ('tooLarge', 'corrupt', 'stale', 'parse'))
                                        OR m.offline_failure IS NOT NULL THEN 1 ELSE 0 END), 0) AS failed,
                    COALESCE(SUM(CASE WHEN m.body_state = 'ready' AND COALESCE(b.is_partial, 1) = 0 THEN COALESCE(b.raw_size, 0) ELSE 0 END), 0) AS bytes,
                    COALESCE(SUM(CASE WHEN NOT (m.body_state = 'ready' AND COALESCE(b.is_partial, 1) = 0)
                                       AND NOT ((m.body_state = 'failed' AND m.body_failure IN ('tooLarge', 'corrupt', 'stale', 'parse'))
                                                OR m.offline_failure IS NOT NULL)
                                      THEN COALESCE(m.size, 0) ELSE 0 END), 0) AS estimated_bytes
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             LEFT JOIN folder_preferences fp ON fp.folder_id = f.id
             JOIN messages m ON m.folder_id = f.id
             LEFT JOIN message_bodies b ON b.message_id = m.id
             WHERE f.origin = 'remote' AND f.selectable = 1
               AND COALESCE(fp.keep_offline, 0) = 0
               AND COALESCE(fp.sync_paused, 0) = 0
               AND f.role NOT IN ('junk', 'trash')
               AND (?1 IS NULL OR f.account_id = ?1)
               AND m.remote_state = 'present' AND m.hidden = 0
               AND m.sync_link_state = 'linked'
               AND (?2 IS NULL OR m.received_at >= ?2)
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
             GROUP BY f.id
             HAVING total - done - failed > 0
             ORDER BY f.account_id, (f.role = 'inbox') DESC, (f.role = 'sent') DESC, f.name, f.id",
        )?;
        struct WindowActiveRow {
            folder_id: String,
            account_id: String,
            attributes: String,
            raw_role: String,
            total: i64,
            done: i64,
            failed: i64,
            bytes: i64,
            estimated_bytes: i64,
        }
        let rows: Vec<WindowActiveRow> = stmt
            .query_map(params![account_id, cutoff_after], |row| {
                Ok(WindowActiveRow {
                    folder_id: row.get(0)?,
                    account_id: row.get(1)?,
                    attributes: row.get(2)?,
                    raw_role: row.get(3)?,
                    total: row.get(4)?,
                    done: row.get(5)?,
                    failed: row.get(6)?,
                    bytes: row.get(7)?,
                    estimated_bytes: row.get(8)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let mut out = Vec::new();
        for WindowActiveRow {
            folder_id,
            account_id,
            attributes,
            raw_role,
            total,
            done,
            failed,
            bytes,
            estimated_bytes,
        } in rows
        {
            if !is_offline_folder(&self.db, &account_id, &attributes)? {
                continue;
            }
            let role = parse_folder_role(&raw_role);
            out.push((
                OfflineFolderSpec {
                    folder_id,
                    account_id,
                    role,
                    keep_offline: false,
                    sync_paused: false,
                    eligible_for_window: true,
                    scope: OfflineFolderScope::Window {
                        cutoff_after: cutoff_after.map(str::to_owned),
                    },
                },
                OfflineFolderMetrics {
                    done: u32::try_from(done).unwrap_or(u32::MAX),
                    total: u32::try_from(total).unwrap_or(u32::MAX),
                    failed: u32::try_from(failed).unwrap_or(u32::MAX),
                    bytes: non_negative(bytes),
                    estimated_bytes: non_negative(estimated_bytes),
                    failure_reasons: Vec::new(),
                },
            ));
        }
        Ok(out)
    }

    /// Folders that should have a visible offline status: kept offline, or
    /// holding bodies pinned by an offline download (including one-shot runs).
    pub(crate) fn offline_visible_folders(
        &self,
        account_id: Option<&str>,
    ) -> Result<Vec<OfflineFolderSpec>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT f.id, f.account_id, COALESCE(fp.keep_offline, 0),
                    COALESCE(fp.sync_paused, 0), f.attributes, f.role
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
                   WHERE m.folder_id = f.id AND m.hidden = 0 AND m.body_retention = 'pinned'
                     AND m.body_state = 'ready' AND b.is_partial = 0
                 )
               )
             ORDER BY f.account_id, (f.role = 'inbox') DESC, f.name, f.id",
        )?;
        let rows: Vec<(String, String, bool, bool, String, String)> = stmt
            .query_map([account_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut folders = Vec::new();
        for (folder_id, account_id, keep_offline, sync_paused, attributes, raw_role) in rows {
            let supported = is_offline_folder(&self.db, &account_id, &attributes)?;
            if keep_offline && !supported {
                continue;
            }
            let role = parse_folder_role(&raw_role);
            folders.push(OfflineFolderSpec {
                folder_id,
                account_id,
                role,
                keep_offline: keep_offline && supported,
                sync_paused,
                eligible_for_window: supported && role_eligible_for_window(role),
                scope: OfflineFolderScope::Explicit,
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

    pub(crate) fn offline_folder_metrics_scoped(
        &self,
        spec: &OfflineFolderSpec,
    ) -> Result<OfflineFolderMetrics, AppError> {
        folder_offline_metrics(&self.db, &spec.folder_id, spec.cutoff_after(), spec.pin())
    }

    /// Pending messages for one folder, newest first. Permanently skipped
    /// messages (oversized / corrupt / stale) are excluded so they never loop.
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn offline_pending_candidates(
        &self,
        folder_id: &str,
        limit: u32,
    ) -> Result<Vec<String>, AppError> {
        self.offline_pending_candidates_query(folder_id, None, true, limit)
    }

    pub(crate) fn offline_pending_candidates_scoped(
        &self,
        spec: &OfflineFolderSpec,
        limit: u32,
    ) -> Result<Vec<String>, AppError> {
        self.offline_pending_candidates_query(
            &spec.folder_id,
            spec.cutoff_after(),
            spec.pin(),
            limit,
        )
    }

    fn offline_pending_candidates_query(
        &self,
        folder_id: &str,
        cutoff_after: Option<&str>,
        require_pinned: bool,
        limit: u32,
    ) -> Result<Vec<String>, AppError> {
        let pin_flag = i32::from(require_pinned);
        let cutoff = cutoff_after.unwrap_or("");
        let mut out: Vec<String> = Vec::new();
        // Split non-failed before failed so both queries walk `messages_by_folder`
        // directly in `(received_at DESC, id DESC)` order with zero temp B-tree sort.
        for state_clause in ["m.body_state <> 'failed'", "m.body_state = 'failed'"] {
            let remaining = (limit as usize).saturating_sub(out.len());
            if remaining == 0 {
                break;
            }
            let mut stmt = self.db.prepare_cached(&format!(
                "SELECT m.id FROM messages m INDEXED BY messages_by_folder
                 LEFT JOIN message_bodies b ON b.message_id = m.id
                 WHERE m.folder_id = ?1 AND m.remote_state = 'present' AND m.hidden = 0
                   AND m.sync_link_state = 'linked'
                   AND m.received_at >= ?2
                   AND {state_clause}
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                   AND NOT (
                     m.body_state = 'ready' AND COALESCE(b.is_partial, 1) = 0
                     AND (?3 = 0 OR m.body_retention IN ('pinned', 'authoritative'))
                   )
                   AND NOT (
                     m.body_state = 'failed'
                     AND m.body_failure IN ('tooLarge', 'corrupt', 'stale', 'parse')
                   )
                   AND m.offline_failure IS NULL
                 ORDER BY m.received_at DESC, m.id DESC
                 LIMIT ?4"
            ))?;
            let rows = stmt
                .query_map(
                    params![folder_id, cutoff, pin_flag, remaining as i64],
                    |row| row.get::<_, String>(0),
                )?
                .collect::<Result<Vec<_>, _>>()?;
            out.extend(rows);
        }
        Ok(out)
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
        let metrics = folder_offline_metrics(&self.db, folder_id, None, true)?;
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

    /// Offline cache usage across remote folders (all ready `'pinned'` and
    /// `'cache'` bodies, including partial caches; excludes `authoritative`).
    pub(crate) fn offline_storage_summary(&self) -> Result<OfflineStorageSummary, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT f.id, f.account_id, f.name, a.display_name, COALESCE(fp.keep_offline, 0),
                    COALESCE((SELECT SUM(COALESCE(b.raw_size, 0))
                      FROM messages m
                      JOIN message_bodies b ON b.message_id = m.id
                      WHERE m.folder_id = f.id AND m.hidden = 0
                        AND m.body_retention IN ('pinned', 'cache')
                        AND m.body_state = 'ready'), 0),
                    COALESCE((SELECT COUNT(*)
                      FROM messages m
                      JOIN message_bodies b ON b.message_id = m.id
                      WHERE m.folder_id = f.id AND m.hidden = 0
                        AND m.body_retention IN ('pinned', 'cache')
                        AND m.body_state = 'ready'), 0)
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             LEFT JOIN folder_preferences fp ON fp.folder_id = f.id
             WHERE f.origin = 'remote' AND f.selectable = 1
               AND (
                 COALESCE(fp.keep_offline, 0) = 1
                 OR EXISTS (
                   SELECT 1 FROM messages m
                   JOIN message_bodies b ON b.message_id = m.id
                   WHERE m.folder_id = f.id AND m.hidden = 0
                     AND m.body_retention IN ('pinned', 'cache')
                     AND m.body_state = 'ready'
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
               AND m.hidden = 0 AND b.is_partial = 0
             ORDER BY m.account_id",
        )?;
        Ok(stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Returns `Some(size)` when `message_id` is still a pending offline
    /// candidate for `spec` (present, linked, not deleted, not complete, and
    /// not already permanently skipped in SQLite), or `None` otherwise.
    pub(crate) fn offline_pending_message_size_in(
        &self,
        spec: &OfflineFolderSpec,
        message_id: &str,
    ) -> Result<Option<u64>, AppError> {
        let pin_flag = i32::from(spec.pin());
        let size: Option<i64> = self
            .db
            .query_row(
                "SELECT COALESCE(m.size, 0) FROM messages m
                 LEFT JOIN message_bodies b ON b.message_id = m.id
                 WHERE m.id = ?1
                   AND m.folder_id = ?2
                   AND m.remote_state = 'present' AND m.hidden = 0
                   AND m.sync_link_state = 'linked'
                   AND (?3 IS NULL OR m.received_at >= ?3)
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                   AND NOT (
                     m.body_state = 'ready' AND COALESCE(b.is_partial, 1) = 0
                     AND (?4 = 0 OR m.body_retention IN ('pinned', 'authoritative'))
                   )
                   AND NOT (
                     m.body_state = 'failed'
                     AND m.body_failure IN ('tooLarge', 'corrupt', 'stale', 'parse')
                   )
                   AND m.offline_failure IS NULL",
                params![message_id, &spec.folder_id, spec.cutoff_after(), pin_flag],
                |row| row.get(0),
            )
            .optional()?;
        Ok(size.map(non_negative))
    }

    /// Returns true when the message holds a complete (`is_partial = 0`) ready
    /// body locally, without changing `body_retention`.
    pub(crate) fn offline_verify_window_complete(
        &self,
        message_id: &str,
    ) -> Result<bool, AppError> {
        let complete: bool = self.db.query_row(
            "SELECT EXISTS (
                   SELECT 1 FROM messages m
                   JOIN message_bodies b ON b.message_id = m.id
                   WHERE m.id = ?1 AND m.hidden = 0 AND m.body_state = 'ready' AND b.is_partial = 0
                 )",
            [message_id],
            |row| row.get(0),
        )?;
        Ok(complete)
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

    /// Resets an unopened `fetching` message back to `missing` while recording
    /// a permanent `offline_failure` skip marker, so background offline sync
    /// skips the oversize message without blocking foreground partial reading.
    pub(crate) fn body_reset_with_offline_skip(
        &mut self,
        identity: &BodyIdentity,
        code: BodyFailureCode,
    ) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        if !body_identity_current(&tx, identity)? {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE messages
             SET body_state = 'missing',
                 body_failure = NULL,
                 offline_failure = ?2
             WHERE id = ?1
               AND body_state = 'fetching'
               AND body_retention <> 'authoritative'",
            params![identity.message_id, code.as_db_str()],
        )? > 0;
        if changed {
            tx.prepare_cached("DELETE FROM body_inflight WHERE message_id = ?1")?
                .execute([&identity.message_id])?;
        }
        tx.commit()?;
        Ok(changed)
    }

    fn clear_cached_rows(
        &mut self,
        select_scope_sql: &str,
        update_scope_sql: &str,
        scope_params: &[&dyn rusqlite::ToSql],
        reason: &str,
        timestamp: &str,
        reset_folder_preferences: Option<&str>,
    ) -> Result<(u64, u32), AppError> {
        let tx = self.db.transaction()?;
        // Restrict to rows that actually hold a cached body or offline skip
        // marker on remote folders so header-only `missing` rows and
        // `authoritative` local/POP3 messages are never touched.
        let query = format!(
            "SELECT m.id, b.raw_sha256, COALESCE(b.raw_size, 0)
             FROM messages m
             LEFT JOIN message_bodies b ON b.message_id = m.id
             WHERE {select_scope_sql}
               AND m.body_retention IN ('pinned', 'cache')
               AND (b.message_id IS NOT NULL OR m.body_state = 'ready' OR m.offline_failure IS NOT NULL)"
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
            tx.prepare_cached(
                "UPDATE messages
                 SET body_retention = 'cache',
                     body_state = CASE WHEN body_state = 'ready' THEN 'missing' ELSE body_state END,
                     body_failure = NULL,
                     offline_failure = NULL
                 WHERE id = ?1",
            )?
            .execute([message_id])?;
            super::search_index::refresh_message(&tx, message_id)?;
        }
        if !hashes.is_empty() {
            retire_blob_hashes(&tx, hashes.iter().map(String::as_str), reason, timestamp)?;
        }
        // Clear any remaining permanent skip markers inside the remote scope.
        tx.execute(
            &format!(
                "UPDATE messages SET offline_failure = NULL
                 WHERE {update_scope_sql} AND offline_failure IS NOT NULL"
            ),
            scope_params,
        )?;
        if let Some(folder_id) = reset_folder_preferences {
            tx.execute(
                "UPDATE folder_preferences SET keep_offline = 0, updated_at = ?2
                 WHERE folder_id = ?1 AND keep_offline = 1
                   AND EXISTS (SELECT 1 FROM folders f WHERE f.id = folder_preferences.folder_id AND f.origin = 'remote')",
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
                 WHERE keep_offline = 1
                   AND EXISTS (SELECT 1 FROM folders f WHERE f.id = folder_preferences.folder_id AND f.origin = 'remote')",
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

    /// Clears one folder's cached remote bodies (`'pinned'` and `'cache'`),
    /// retires their blobs, and turns off `keep_offline` for the folder so it
    /// is not immediately downloaded again.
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
        self.clear_cached_rows(
            "m.folder_id = ?1 AND EXISTS (SELECT 1 FROM folders f WHERE f.id = m.folder_id AND f.origin = 'remote')",
            "folder_id = ?1 AND EXISTS (SELECT 1 FROM folders f WHERE f.id = messages.folder_id AND f.origin = 'remote')",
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

    /// Clears every cached/pinned offline body across all remote folders and
    /// turns off `keep_offline` everywhere. Returns cleared bytes/messages.
    pub(crate) fn offline_clear_all(&mut self) -> Result<(u64, u32), AppError> {
        let timestamp = now();
        self.clear_cached_rows(
            "m.folder_id IN (SELECT id FROM folders WHERE origin = 'remote')",
            "folder_id IN (SELECT id FROM folders WHERE origin = 'remote')",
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
