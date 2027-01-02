//! Deletions waiting to be carried out on the server.
//!
//! Asking to delete hides the messages at once and schedules the server work
//! a few seconds later, so the user can still take it back. The account's
//! write-back worker claims due rows (after which undo is refused), moves them
//! into Trash or expunges them, and then turns each message into a `deleted`
//! tombstone. A deletion that cannot be done gives the message back.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{OptionalExtension, Transaction, params};
use uuid::Uuid;

use super::{
    Storage,
    bodies::{BlobStore, StoredBlob},
    search_index,
};
use crate::error::{AppError, ErrorCode};

/// The most messages one request may delete.
pub(crate) const MAX_DELETION_BATCH: usize = 500;

/// What a delete request turned into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScheduledDeletion {
    pub(crate) batch_id: String,
    pub(crate) due_at: DateTime<Utc>,
    /// Whether any of the messages is expunged rather than moved to Trash.
    pub(crate) permanent: bool,
    /// Accounts whose worker has new work, without repeats.
    pub(crate) account_ids: Vec<String>,
    /// Ids a `partial` request skipped, in input order.
    pub(crate) skipped_ids: Vec<String>,
}

/// A due deletion as the write-back worker needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingDeletion {
    pub(crate) batch_id: String,
    pub(crate) message_id: String,
    pub(crate) folder_id: String,
    pub(crate) folder_remote_name: String,
    pub(crate) uid_validity: u32,
    pub(crate) uid: u32,
    /// The Trash folder to move into; `None` expunges for good.
    pub(crate) target_remote_name: Option<String>,
    pub(crate) attempts: u32,
    /// How far copying the message into Trash got.
    pub(crate) trash_copy: TrashCopy,
}

/// How far moving a message into Trash with `UID COPY` got, on a server
/// without `MOVE`. Every other way of deleting stays at `NotSent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrashCopy {
    /// No copy was sent.
    NotSent,
    /// A copy was sent but its answer never came: it may be in Trash already.
    /// Such a deletion is given back, never copied a second time.
    Sent,
    /// The server confirmed the copy; only removing the original is left.
    Landed,
}

impl TrashCopy {
    fn from_column(value: u8) -> Self {
        match value {
            1 => Self::Sent,
            2 => Self::Landed,
            _ => Self::NotSent,
        }
    }

    fn column(self) -> u8 {
        match self {
            Self::NotSent => 0,
            Self::Sent => 1,
            Self::Landed => 2,
        }
    }
}

/// What a network-free local deletion round did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LocalDeletionReport {
    /// Messages turned into tombstones (expunged for good).
    pub(crate) deleted: u32,
    /// Messages moved into the account's local Trash, keeping their local id.
    pub(crate) moved_to_trash: u32,
    /// Messages given back because their folder or Trash vanished.
    pub(crate) abandoned: u32,
}

/// Rows still claimed by the worker after this many failed rounds are given
/// back to the user instead of staying hidden for ever. A round whose
/// connection broke after a command went out counts too.
pub(crate) const MAX_DELETION_ATTEMPTS: u32 = 5;

fn timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse_timestamp(value: &str) -> Result<DateTime<Utc>, AppError> {
    DateTime::parse_from_rfc3339(value)
        .map(|at| at.with_timezone(&Utc))
        .map_err(|_| AppError::new(ErrorCode::Internal))
}

/// Puts back the unread number a hidden unread message took away.
///
/// Mirror accounts only adjust a count the server has actually reported;
/// local/owning accounts keep their count locally, whether or not a STATUS
/// observation ever stamped the folder.
fn adjust_unread(
    tx: &Transaction<'_>,
    message_id: &str,
    delta: i64,
    local_counts: bool,
) -> Result<(), AppError> {
    tx.prepare_cached(
        "UPDATE folders SET unread_count = MAX(0, unread_count + ?2)
         WHERE id = (SELECT folder_id FROM messages WHERE id = ?1 AND is_read = 0)
           AND (synced_at <> '' OR ?3)",
    )?
    .execute(params![message_id, delta, local_counts])?;
    Ok(())
}

pub(super) const REBUILD_SELECTIONS: &str =
    "SELECT d.message_id,d.folder_id,m.sync_link_state<>'linked'
    FROM message_deletions d CROSS JOIN messages m ON m.id=d.message_id
    JOIN accounts a ON a.id=d.account_id AND a.mailbox_source_id=d.mailbox_source_id
    WHERE d.selected_id IS NULL AND m.is_read=0 AND m.remote_state='present'
      AND m.account_id=d.account_id AND m.mailbox_source_id=d.mailbox_source_id
      AND m.folder_id=d.folder_id AND m.uid=d.uid AND m.uid_validity=d.uid_validity
      AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
      AND m.id NOT IN (SELECT message_id FROM message_moves)";

/// A salvaged deletion without its proof is indistinguishable from an ordinary
/// deletion. Give every selection back before the rebuilt database goes live,
/// including claimed work. Never replay a partially completed Trash copy.
pub(super) fn give_back_after_rebuild(tx: &Transaction<'_>, partial: bool) -> Result<(), AppError> {
    let mut owned = HashMap::new();
    let mut accounts = tx.prepare(
        "SELECT id FROM accounts a WHERE ?1
         OR EXISTS (SELECT 1 FROM message_deletions WHERE account_id=a.id)",
    )?;
    let mut folders = tx.prepare(
        "SELECT id,synced_at FROM folders WHERE account_id=?1 AND (origin='local' OR ?2)
         AND (?3 OR id IN (SELECT folder_id FROM message_deletions WHERE account_id=?1))",
    )?;
    for account in accounts.query_map([partial], |r| r.get::<_, String>(0))? {
        let account = account?;
        let capabilities = Storage::account_backend_in(tx, &account)?.capabilities;
        let mut rows = folders.query(params![
            account,
            !capabilities.supports_server_delete,
            partial
        ])?;
        while let Some(row) = rows.next()? {
            owned.insert(row.get::<_, String>(0)?, row.get::<_, String>(1)?);
        }
    }

    // Only the selected position took a primary count. The cascade releases
    // sibling labels through release_deletion_label exactly once.
    let mut selected = tx.prepare(REBUILD_SELECTIONS)?;
    let mut rows = selected.query([])?;
    while let Some(row) = rows.next()? {
        if !owned.contains_key(&row.get::<_, String>(1)?) {
            adjust_unread(tx, &row.get::<_, String>(0)?, 1, row.get(2)?)?;
        }
    }
    tx.execute("DELETE FROM message_deletions", [])?;
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM message_deletions)
             OR EXISTS(SELECT 1 FROM saved_copy_deletions)
             OR EXISTS(SELECT 1 FROM unverified_deletions)",
        [],
        |r| r.get(0),
    )? {
        return Err(AppError::new(ErrorCode::StorageCorrupt));
    }
    // A local delivery may already have excluded pending deletions from both
    // totals. Recount affected local/POP3 folders, or all if rows were lost.
    // Remote mirrors may have only a partial window and must wait for sync.
    for (folder, synced_at) in owned {
        super::sequenced::recount_folder(tx, &folder, &synced_at)?;
    }
    Ok(())
}

// The guard is owned by the deletion. A missing source, file or copy must
// not turn the LEFT JOIN into an apparently unguarded operation.
pub(super) const SAVED_PROOF: &str = "SELECT g.sha256,g.size,
    a.revision=g.revision AND a.mailbox_source_id=d.mailbox_source_id
    AND m.id=d.message_id AND m.account_id=d.account_id AND m.mailbox_source_id=d.mailbox_source_id
    AND m.folder_id=d.folder_id AND m.uid=d.uid AND m.uid_validity=d.uid_validity AND m.remote_state='present'
    AND src.selectable=1 AND src.account_id=d.account_id AND src.mailbox_source_id=d.mailbox_source_id
    AND (src.origin='local' OR m.sync_link_state<>'linked' OR a.protocol_kind IN ('pop3','local')
        OR EXISTS(SELECT 1 FROM folder_sync_cursors cur WHERE cur.folder_id=d.folder_id AND cur.uid_validity=d.uid_validity))
    AND (d.permanent=1 OR EXISTS(SELECT 1 FROM folders t WHERE t.id=d.target_folder_id
        AND t.account_id=d.account_id AND t.mailbox_source_id=d.mailbox_source_id AND t.selectable=1 AND t.role='trash'))
    AND coalesce(v.position_version,0)=g.position_version AND coalesce(v.content_version,0)=g.content_version
    AND m.body_state='ready' AND b.is_partial=0 AND b.raw_sha256=g.sha256 AND b.raw_size=g.size
    AND m.id NOT IN (SELECT message_id FROM message_moves)
    AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
    AND m.id NOT IN (SELECT message_id FROM message_content_pending),
    g.message_id NOT IN (SELECT message_id FROM unverified_deletions)
    AND c.folder_id=g.target_id AND c.sync_link_state='local_only' AND c.body_retention='authoritative'
    AND c.remote_state='present' AND c.body_state='ready' AND f.selectable=1 AND f.role='other' AND f.origin='local'
    AND cb.raw_sha256=g.sha256 AND cb.raw_size=g.size AND cb.is_partial=0
    AND c.id NOT IN (SELECT message_id FROM message_deletions)
    AND c.id NOT IN (SELECT message_id FROM message_content_pending)
    AND c.id NOT IN (SELECT message_id FROM message_move_resolutions)
    FROM saved_copy_deletions g LEFT JOIN message_deletions d ON d.message_id=g.message_id
    LEFT JOIN folders src ON src.id=d.folder_id
    LEFT JOIN messages m ON m.id=g.message_id LEFT JOIN accounts a ON a.id=m.account_id
    LEFT JOIN message_versions v ON v.message_id=m.id LEFT JOIN message_bodies b ON b.message_id=m.id
    LEFT JOIN messages c ON c.id=g.copy_id LEFT JOIN folders f ON f.id=c.folder_id AND f.account_id=c.account_id
    LEFT JOIN message_bodies cb ON cb.message_id=c.id WHERE g.message_id=?1
    UNION ALL SELECT '',0,0,0 FROM unverified_deletions WHERE message_id=?1
    AND NOT EXISTS(SELECT 1 FROM saved_copy_deletions WHERE message_id=?1)";

pub(super) const BATCH_MEMBERS: &str = "SELECT d.message_id FROM message_deletions d
    WHERE d.batch_id=?1 AND d.selected_id IS NULL";

// Only inspect due batches, not a mailbox. A worker for one account must
// check all still-pending sources, including local or other-account members.
pub(super) const BATCH_FILES: &str = "SELECT g.sha256,g.size FROM message_deletions d
    CROSS JOIN saved_copy_deletions g ON g.message_id=d.message_id
    WHERE d.batch_id IN (SELECT batch_id FROM message_deletions WHERE account_id=?1
        AND selected_id IS NULL AND (started=1 OR due_at<=?2))";

pub(crate) struct PendingFiles {
    store: BlobStore,
    blobs: HashSet<(String, u32)>,
}

#[derive(Default)]
pub(crate) struct VerifiedFiles(HashSet<(String, u32)>);

impl PendingFiles {
    // No application service or database lock is needed while hashing.
    pub(crate) fn verify(self) -> Result<VerifiedFiles, AppError> {
        let mut valid = VerifiedFiles::default();
        for (sha256, size) in self.blobs {
            let blob = StoredBlob {
                sha256,
                size: size.into(),
            };
            if self.store.verify_for_use(&blob)? {
                valid.0.insert((blob.sha256, size));
            }
        }
        Ok(valid)
    }
}

fn proof_valid(
    db: &rusqlite::Connection,
    files: &BlobStore,
    id: &str,
    verified: Option<&VerifiedFiles>,
) -> Result<bool, AppError> {
    let proof = db
        .prepare_cached(SAVED_PROOF)?
        .query_row([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u32>(1)?,
                r.get::<_, Option<bool>>(2)?.unwrap_or(false),
                r.get::<_, Option<bool>>(3)?.unwrap_or(false),
            ))
        })
        .optional()?;
    let Some((sha256, size, source_valid, copy_valid)) = proof else {
        return Ok(true);
    };
    // Unverified legacy rows have no source proof. A new batch losing a
    // copy blocks dispatch, but does not invalidate an in-flight receipt
    // for a source whose identity and version are still proven.
    let Some(verified) = verified else {
        return Ok(source_valid);
    };
    if !source_valid || !copy_valid || !verified.0.contains(&(sha256.clone(), size)) {
        return Ok(false);
    }
    let blob = StoredBlob {
        sha256,
        size: size.into(),
    };
    Ok(files.require_live(&blob).is_ok())
}

fn invalid_saved_batches<'a>(
    db: &rusqlite::Connection,
    files: &BlobStore,
    verified: &VerifiedFiles,
    batches: impl Iterator<Item = &'a String>,
) -> Result<HashSet<String>, AppError> {
    let mut invalid = HashSet::new();
    let mut members = db.prepare_cached(BATCH_MEMBERS)?;
    for batch in batches.collect::<HashSet<_>>() {
        let mut ids = members.query([batch])?;
        while let Some(row) = ids.next()? {
            if !proof_valid(db, files, &row.get::<_, String>(0)?, Some(verified))? {
                invalid.insert(batch.clone());
                break;
            }
        }
    }
    // Remember a failed preflight across independent account workers, even
    // after the failing row itself has been released and its proof cascaded.
    for batch in &invalid {
        db.prepare_cached(
            "INSERT OR IGNORE INTO unverified_deletions
            SELECT message_id FROM message_deletions WHERE batch_id=?1 AND selected_id IS NULL",
        )?
        .execute([batch])?;
    }
    Ok(invalid)
}

impl Storage {
    pub(crate) fn due_files(
        &self,
        account: &str,
        now: DateTime<Utc>,
    ) -> Result<PendingFiles, AppError> {
        let blobs = self
            .db
            .prepare_cached(BATCH_FILES)?
            .query_map(params![account, timestamp(now)], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(PendingFiles {
            store: self.blobs.clone(),
            blobs,
        })
    }

    pub(crate) fn dispatch_files(&self, ids: &[String]) -> Result<Option<PendingFiles>, AppError> {
        let mut blobs = HashSet::new();
        let mut stmt = self
            .db
            .prepare_cached("SELECT sha256,size FROM saved_copy_deletions WHERE message_id=?1")?;
        for id in ids {
            if let Some(blob) = stmt
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?
            {
                blobs.insert(blob);
            }
        }
        Ok((!blobs.is_empty()).then(|| PendingFiles {
            store: self.blobs.clone(),
            blobs,
        }))
    }

    #[cfg(test)]
    pub(crate) fn deletion_current(&self, id: &str, batch: &str) -> Result<bool, AppError> {
        let verified = self
            .dispatch_files(&[id.to_owned()])?
            .map(PendingFiles::verify)
            .transpose()?
            .unwrap_or_default();
        self.deletion_authorized(id, batch, Some(&verified))
    }

    pub(crate) fn deletion_authorized(
        &self,
        id: &str,
        batch: &str,
        verified: Option<&VerifiedFiles>,
    ) -> Result<bool, AppError> {
        let owned: bool = self.db.prepare_cached("SELECT EXISTS(SELECT 1 FROM message_deletions d
            JOIN messages m ON m.id=d.message_id AND m.account_id=d.account_id AND m.mailbox_source_id=d.mailbox_source_id
            JOIN accounts a ON a.id=d.account_id AND a.mailbox_source_id=d.mailbox_source_id
            JOIN folders f ON f.id=d.folder_id AND f.selectable=1
            JOIN folder_sync_cursors c ON c.folder_id=f.id AND c.uid_validity=d.uid_validity
            WHERE d.message_id=?1 AND d.batch_id=?2 AND d.started=1 AND d.selected_id IS NULL
            AND m.folder_id=d.folder_id AND m.uid_validity=d.uid_validity AND m.uid=d.uid
            AND (d.permanent=1 OR EXISTS(SELECT 1 FROM folders t WHERE t.id=d.target_folder_id
                AND t.mailbox_source_id=d.mailbox_source_id AND t.account_id=d.account_id AND t.selectable=1 AND t.role='trash'))
            AND m.sync_link_state='linked' AND m.remote_state='present'
            AND m.id NOT IN (SELECT message_id FROM message_move_resolutions))")?.query_row(params![id,batch],|r|r.get(0))?;
        Ok(owned && proof_valid(&self.db, &self.blobs, id, verified)?)
    }

    /// Hides the messages and schedules their deletion for `due_at`.
    ///
    /// A message outside Trash goes to the account's Trash folder. One already
    /// in Trash, or in an account without one, is expunged for good, which is
    /// refused unless the caller says the user confirmed it.
    ///
    /// Without `partial` any message that cannot be deleted fails the whole
    /// request with `notFound`. With it such messages are skipped and listed;
    /// only when every one is skipped is the request `notFound`.
    #[cfg(test)]
    pub(crate) fn schedule_deletion_with(
        &mut self,
        message_ids: &[String],
        confirmed_permanent: bool,
        partial: bool,
        now: DateTime<Utc>,
        delay: Duration,
    ) -> Result<ScheduledDeletion, AppError> {
        self.schedule_deletion_with_mark_read(
            message_ids,
            confirmed_permanent,
            partial,
            false,
            now,
            delay,
        )
    }

    /// Like [`Self::schedule_deletion_with`]; when `mark_read_on_trash` is true,
    /// non-permanent deletions (moves to Trash) mark unread messages as read in
    /// the same transaction so Trash and the server both receive them read.
    pub(crate) fn schedule_deletion_with_mark_read(
        &mut self,
        message_ids: &[String],
        confirmed_permanent: bool,
        partial: bool,
        mark_read_on_trash: bool,
        now: DateTime<Utc>,
        delay: Duration,
    ) -> Result<ScheduledDeletion, AppError> {
        self.schedule_checked_deletion(
            message_ids,
            confirmed_permanent,
            partial,
            mark_read_on_trash,
            (now, delay),
            None,
        )
    }

    pub(crate) fn schedule_checked_deletion(
        &mut self,
        message_ids: &[String],
        confirmed_permanent: bool,
        partial: bool,
        mark_read_on_trash: bool,
        (now, delay): (DateTime<Utc>, Duration),
        copies: Option<super::local::SavedCopies<'_>>,
    ) -> Result<ScheduledDeletion, AppError> {
        let mut seen: HashSet<&str> = HashSet::with_capacity(message_ids.len());
        let mut ids: Vec<&str> = Vec::with_capacity(message_ids.len());
        for id in message_ids {
            if seen.insert(id.as_str()) {
                ids.push(id);
            }
        }
        if ids.is_empty() || ids.len() > MAX_DELETION_BATCH {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let backends = self.account_backend_map()?;
        let tx = self.db.transaction()?;
        if let Some(copies) = &copies {
            copies.check(&tx, &self.blobs, message_ids)?;
        }
        let batch_id = Uuid::new_v4().to_string();
        let due_at = now + delay;
        let mut permanent_any = false;
        let mut account_ids: Vec<String> = Vec::new();
        let mut skipped_ids: Vec<String> = Vec::new();
        // A batch may explicitly include both Trash and another label. Only
        // the confirmed Trash selection is allowed to subsume both requests.
        if confirmed_permanent && ids.len() > 1 {
            let trash_ids = tx
                .prepare_cached(
                    "SELECT m.id FROM json_each(?1) j CROSS JOIN messages m ON m.id=j.value
               JOIN folders f ON f.id=m.folder_id WHERE f.role='trash'",
                )?
                .query_map([super::encode(&ids)?], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<HashSet<_>>>()?;
            ids.sort_by_key(|id| !trash_ids.contains(*id));
        }
        let mut hidden = HashSet::new();
        for id in ids {
            if hidden.contains(id) {
                continue;
            }
            // Only a message the user can see can be deleted; one already
            // waiting for deletion is hidden and so reads as missing too.
            type CandidateRow = (String, String, String, String, String, String, u32, u32);
            let row: Option<CandidateRow> = tx
                .prepare_cached(
                    "SELECT m.account_id, m.mailbox_source_id, m.folder_id, f.role, f.origin,
                            m.sync_link_state, m.uid_validity, m.uid
                     FROM messages m
                     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                     JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                          AND f.mailbox_source_id = m.mailbox_source_id
                     WHERE m.id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
                       AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                       AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)",
                )?
                .query_row([id], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                })
                .optional()?;
            let Some((
                account_id,
                source_id,
                folder_id,
                role,
                origin,
                sync_link_state,
                uid_validity,
                uid,
            )) = row
            else {
                if partial {
                    skipped_ids.push(id.to_owned());
                    continue;
                }
                return Err(AppError::new(ErrorCode::NotFound));
            };
            let capabilities = backends
                .get(&account_id)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?
                .capabilities;
            let supports_server_delete = capabilities.supports_server_delete;
            let origin = crate::mail::FolderOrigin::from_db_str(&origin)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
            let sync_link = crate::mail::SyncLinkState::from_db_str(&sync_link_state)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
            let needs_server = supports_server_delete
                && origin == crate::mail::FolderOrigin::Remote
                && sync_link == crate::mail::SyncLinkState::Linked;
            if !supports_server_delete
                && capabilities.supports_server_folders
                && origin == crate::mail::FolderOrigin::Remote
                && sync_link == crate::mail::SyncLinkState::Linked
            {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            let trash: Option<String> = if role == "trash" {
                None
            } else if needs_server {
                tx.prepare_cached(
                    "SELECT id FROM folders
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'trash'
                       AND origin = 'remote' AND selectable = 1
                     ORDER BY remote_name LIMIT 1",
                )?
                .query_row(params![account_id, source_id], |row| row.get(0))
                .optional()?
            } else if capabilities.supports_server_folders {
                // On mirror backends (IMAP/EWS), a local-only deletion must never
                // move a row into a server-mirrored `origin = 'remote'` Trash folder
                // without server upload; only an `origin = 'local'` Trash qualifies.
                tx.prepare_cached(
                    "SELECT id FROM folders
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'trash'
                       AND origin = 'local' AND selectable = 1
                     ORDER BY remote_name LIMIT 1",
                )?
                .query_row(params![account_id, source_id], |row| row.get(0))
                .optional()?
            } else {
                tx.prepare_cached(
                    "SELECT id FROM folders
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'trash'
                       AND selectable = 1
                     ORDER BY (origin = 'local') DESC, remote_name LIMIT 1",
                )?
                .query_row(params![account_id, source_id], |row| row.get(0))
                .optional()?
            };
            let permanent = trash.is_none();
            if permanent && !confirmed_permanent {
                return Err(AppError::new(ErrorCode::ConfirmationRequired));
            }
            permanent_any |= permanent;
            if !permanent && mark_read_on_trash {
                let _ = super::flag_changes::mark_unread_message_in_tx(
                    &tx,
                    &backends,
                    id,
                    &timestamp(now),
                )?;
            }
            // Without a Trash target, expunging a non-Trash UID only removes
            // that label. A real trash operation hides confirmed labels, except
            // for a copy already in Trash. Never adopt a pending move.
            let labels = if needs_server && (!permanent || role == "trash") {
                tx.prepare_cached("SELECT l.sibling_id FROM message_object_links l
                    JOIN folders f ON f.id=l.sibling_folder_id
                    WHERE l.message_id=?1 AND (?2 OR f.role<>'trash')
                      AND NOT EXISTS(SELECT 1 FROM message_moves v WHERE v.message_id=l.sibling_id)")?
                    .query_map(params![id,permanent],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
            } else {
                Vec::new()
            };
            tx.prepare_cached(
                "INSERT INTO message_deletions (
                    message_id, batch_id, account_id, mailbox_source_id, folder_id,
                    uid_validity, uid, target_folder_id, permanent, due_at, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )?
            .execute(params![
                id,
                batch_id,
                account_id,
                source_id,
                folder_id,
                uid_validity,
                uid,
                trash,
                permanent,
                timestamp(due_at),
                timestamp(now),
            ])?;
            for label in labels {
                tx.prepare_cached("INSERT INTO message_deletions(message_id,batch_id,account_id,mailbox_source_id,folder_id,
                       uid_validity,uid,target_folder_id,permanent,due_at,created_at,selected_id)
                    SELECT m.id,d.batch_id,d.account_id,d.mailbox_source_id,m.folder_id,m.uid_validity,m.uid,
                           d.target_folder_id,d.permanent,d.due_at,d.created_at,d.message_id
                    FROM messages m JOIN message_deletions d ON d.message_id=?1 WHERE m.id=?2")?
                    .execute(params![id,label])?;
                adjust_unread(&tx, &label, -1, false)?;
                hidden.insert(label);
            }
            let local_counts = !needs_server;
            adjust_unread(&tx, id, -1, local_counts)?;
            if !account_ids.contains(&account_id) {
                account_ids.push(account_id);
            }
        }
        if account_ids.is_empty() {
            // Everything was skipped: nothing to schedule or undo.
            return Err(AppError::new(ErrorCode::NotFound));
        }
        if let Some(batch) = &copies {
            batch.bind(&tx, &batch_id)?;
        }
        if copies.is_some_and(|batch| (batch.cancelled)()) {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        tx.commit()?;
        Ok(ScheduledDeletion {
            batch_id,
            due_at,
            permanent: permanent_any,
            account_ids,
            skipped_ids,
        })
    }

    /// Takes back a deletion the worker has not started, showing its messages
    /// again. Returns the accounts touched. A batch that is already running is
    /// refused; one that is gone (finished or given back) reads as missing.
    pub(crate) fn cancel_deletion(&mut self, batch_id: &str) -> Result<Vec<String>, AppError> {
        self.cancel_deletion_for_accounts(batch_id, |_| true)
            .map(|(accounts, _)| accounts)
    }

    /// Like [`Self::cancel_deletion`], but also enforces an account-scope
    /// predicate before inspecting `started` (so out-of-scope batches report
    /// `notFound`) and returns both touched accounts and restored `message_id`s.
    pub(crate) fn cancel_deletion_for_accounts(
        &mut self,
        batch_id: &str,
        allowed: impl Fn(&str) -> bool,
    ) -> Result<(Vec<String>, Vec<String>), AppError> {
        let backends = self.account_backend_map()?;
        let tx = self.db.transaction()?;
        let rows: Vec<(String, String, bool, bool)> = {
            let mut statement = tx.prepare(
                "SELECT d.message_id, d.account_id, d.started,
                        COALESCE(f.origin = 'local' OR m.sync_link_state <> 'linked', 0)
                 FROM message_deletions d
                 LEFT JOIN folders f ON f.id = d.folder_id
                 LEFT JOIN messages m ON m.id = d.message_id
                 WHERE d.batch_id = ?1 AND d.selected_id IS NULL",
            )?;
            statement
                .query_map([batch_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<Result<_, _>>()?
        };
        if rows.is_empty() {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        if rows.iter().any(|(_, acct, _, _)| !allowed(acct)) {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        // Undo is all or nothing: half a batch coming back would be confusing.
        if rows.iter().any(|(_, _, started, _)| *started) {
            return Err(AppError::new(ErrorCode::AlreadyDeleting));
        }
        let mut account_ids: Vec<String> = Vec::new();
        let mut restored_ids: Vec<String> = Vec::with_capacity(rows.len());
        for (message_id, account_id, _, local_row) in rows {
            let local_counts = local_row
                || !backends
                    .get(&account_id)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?
                    .capabilities
                    .supports_server_delete;
            adjust_unread(&tx, &message_id, 1, local_counts)?;
            if !account_ids.contains(&account_id) {
                account_ids.push(account_id);
            }
            restored_ids.push(message_id);
        }
        tx.execute(
            "DELETE FROM message_deletions WHERE batch_id = ?1",
            [batch_id],
        )?;
        tx.commit()?;
        Ok((account_ids, restored_ids))
    }

    #[cfg(test)]
    pub(crate) fn claim_due_deletions(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(Vec<PendingDeletion>, u32), AppError> {
        let verified = self.due_files(account_id, now)?.verify()?;
        self.claim_due_deletions_verified(account_id, now, &verified)
    }

    /// Claims the account's deletions that are due, so undo can no longer race
    /// the server. Rows the worker claimed before (a failed earlier round) come
    /// back too. Rows whose folder, Trash or server generation changed since
    /// they were scheduled, or that failed too often, can no longer be carried
    /// out and are given back; their count is returned alongside. Rows whose
    /// copy into Trash went out without an answer (`TrashCopy::Sent`) are still
    /// returned so the write-back layer can give them back without touching the
    /// folder while recording `ImapDeletionGivenBack::CopyUnconfirmed` with the
    /// server's advertised capabilities.
    pub(crate) fn claim_due_deletions_verified(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
        verified: &VerifiedFiles,
    ) -> Result<(Vec<PendingDeletion>, u32), AppError> {
        // A backend that never writes deletions back to a server has no
        // cursor to validate; its source and target folders are the whole
        // address. Local work normally runs in `execute_local_deletions`
        // before this is called, but claiming here must still never abandon
        // cursorless rows.
        let supports_server_delete = self
            .account_capabilities(account_id)?
            .supports_server_delete;
        let generation_check = if supports_server_delete {
            "c.uid_validity = d.uid_validity"
        } else {
            "1"
        };
        let remote_filter = if supports_server_delete {
            "AND NOT (COALESCE(f_any.origin, 'remote') = 'local'
                      OR COALESCE(m.sync_link_state, 'linked') <> 'linked')"
        } else {
            ""
        };
        let tx = self.db.transaction()?;
        type Row = (
            String,
            String,
            Option<String>,
            u32,
            u32,
            bool,
            Option<String>,
            u32,
            u8,
            bool,
            String,
        );
        let rows: Vec<Row> = {
            let mut statement = tx.prepare(&format!(
                "SELECT d.message_id, d.folder_id, f.remote_name, d.uid_validity, d.uid, d.permanent,
                        t.remote_name, d.attempts, d.trash_copy,
                        (a.mailbox_source_id = d.mailbox_source_id AND f.selectable = 1
                         AND m.folder_id=d.folder_id AND m.uid=d.uid AND m.uid_validity=d.uid_validity
                         AND m.account_id=d.account_id AND m.mailbox_source_id=d.mailbox_source_id AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                         AND m.remote_state='present' AND {generation_check}
                         AND d.attempts < {MAX_DELETION_ATTEMPTS}
                         AND (d.permanent = 1 OR (t.id IS NOT NULL AND t.selectable = 1 AND t.role='trash'))) AS usable, d.batch_id
                 FROM message_deletions d
                 JOIN accounts a ON a.id = d.account_id
                 LEFT JOIN folders f_any ON f_any.id = d.folder_id
                 LEFT JOIN folders f ON f.id = d.folder_id AND f.account_id = d.account_id
                      AND f.mailbox_source_id = d.mailbox_source_id
                 LEFT JOIN folder_sync_cursors c ON c.folder_id = d.folder_id
                 LEFT JOIN folders t ON t.id = d.target_folder_id AND t.account_id = d.account_id
                      AND t.mailbox_source_id = d.mailbox_source_id
                 LEFT JOIN messages m ON m.id = d.message_id
                 WHERE d.account_id = ?1 AND d.selected_id IS NULL AND (d.started = 1 OR d.due_at <= ?2)
                   {remote_filter}
                 ORDER BY d.due_at, d.folder_id, d.uid",
            ))?;
            statement
                .query_map(params![account_id, timestamp(now)], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                        row.get::<_, Option<bool>>(9)?.unwrap_or(false),
                        row.get(10)?,
                    ))
                })?
                .collect::<Result<_, _>>()?
        };
        let invalid =
            invalid_saved_batches(&tx, &self.blobs, verified, rows.iter().map(|r| &r.10))?;
        let mut due = Vec::with_capacity(rows.len());
        let mut abandoned = 0;
        for (
            message_id,
            folder_id,
            folder_name,
            uid_validity,
            uid,
            permanent,
            target,
            attempts,
            trash_copy,
            usable,
            batch_id,
        ) in rows
        {
            let (true, Some(folder_remote_name)) =
                (usable && !invalid.contains(&batch_id), folder_name)
            else {
                adjust_unread(&tx, &message_id, 1, !supports_server_delete)?;
                tx.prepare_cached("DELETE FROM message_deletions WHERE message_id = ?1")?
                    .execute([&message_id])?;
                abandoned += 1;
                continue;
            };
            tx.prepare_cached("UPDATE message_deletions SET started = 1 WHERE message_id = ?1")?
                .execute([&message_id])?;
            due.push(PendingDeletion {
                batch_id,
                message_id,
                folder_id,
                folder_remote_name,
                uid_validity,
                uid,
                target_remote_name: if permanent { None } else { target },
                attempts,
                trash_copy: TrashCopy::from_column(trash_copy),
            });
        }
        tx.commit()?;
        Ok((due, abandoned))
    }

    #[cfg(test)]
    pub(crate) fn execute_local_deletions(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
    ) -> Result<LocalDeletionReport, AppError> {
        let verified = self.due_files(account_id, now)?.verify()?;
        self.execute_local_deletions_verified(account_id, now, &verified)
    }

    /// Executes due deletions for an account that never writes them back to a
    /// server. Everything happens in one transaction: moving to Trash keeps
    /// the message row and local id and allocates a fresh target UID, while an
    /// expunge leaves a tombstone. A folder, source or Trash that disappeared
    /// gives the message back instead of abandoning it.
    ///
    /// A POP3 message has no folder cursor and no write-back deletion: this is
    /// the only place its local deletion lands. Moving it to the local Trash
    /// detaches the row from the server and records `deleted_locally_at` on
    /// the ledger, so a `keepForever` account never fetches it back into Inbox;
    /// emptying Trash still never deletes the server's copy on its own.
    pub(crate) fn execute_local_deletions_verified(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
        verified: &VerifiedFiles,
    ) -> Result<LocalDeletionReport, AppError> {
        let backend = self.account_backend(account_id)?.backend;
        let pop3 = backend == crate::accounts::backend::MailBackend::Pop3;
        let capabilities = self.account_capabilities(account_id)?;
        let supports_server_delete = capabilities.supports_server_delete;
        let target_origin_guard = if capabilities.supports_server_folders {
            "AND t.origin = 'local'"
        } else {
            ""
        };
        let tx = self.db.transaction()?;
        let stamp = timestamp(now);
        type Row = (
            String,
            String,
            Option<String>,
            bool,
            Option<String>,
            Option<String>,
            Option<bool>,
            bool,
            Option<String>,
            String,
        );
        let local_filter = if supports_server_delete {
            "AND (COALESCE(f_any.origin, 'remote') = 'local'
                  OR COALESCE(m.sync_link_state, 'linked') <> 'linked')"
        } else {
            ""
        };
        let rows: Vec<Row> = {
            let mut statement = tx.prepare(&format!(
                "SELECT d.message_id, d.folder_id, d.target_folder_id, d.permanent,
                        f.role, m.remote_state, m.is_read,
                        (a.mailbox_source_id = d.mailbox_source_id AND f.id IS NOT NULL
                         AND (d.permanent = 1 OR t.id IS NOT NULL)) AS usable,
                        m.body_state,d.batch_id
                 FROM message_deletions d
                 JOIN accounts a ON a.id = d.account_id
                 LEFT JOIN folders f_any ON f_any.id = d.folder_id
                 LEFT JOIN folders f ON f.id = d.folder_id AND f.account_id = d.account_id
                      AND f.mailbox_source_id = d.mailbox_source_id AND f.selectable = 1
                 LEFT JOIN folders t ON t.id = d.target_folder_id AND t.account_id = d.account_id
                      AND t.mailbox_source_id = d.mailbox_source_id AND t.selectable = 1
                      {target_origin_guard}
                 LEFT JOIN messages m ON m.id = d.message_id
                 WHERE d.account_id = ?1 AND d.selected_id IS NULL AND (d.started = 1 OR d.due_at <= ?2)
                   {local_filter}
                 ORDER BY d.due_at, d.folder_id, d.uid"
            ))?;
            statement
                .query_map(params![account_id, timestamp(now)], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get::<_, Option<bool>>(7)?.unwrap_or(false),
                        row.get(8)?,
                        row.get(9)?,
                    ))
                })?
                .collect::<Result<_, _>>()?
        };
        let invalid = invalid_saved_batches(&tx, &self.blobs, verified, rows.iter().map(|r| &r.9))?;
        let mut report = LocalDeletionReport::default();
        for (
            message_id,
            folder_id,
            target_folder_id,
            permanent,
            source_role,
            remote_state,
            is_read,
            usable,
            body_state,
            batch_id,
        ) in rows
        {
            if !usable || invalid.contains(&batch_id) {
                adjust_unread(&tx, &message_id, 1, true)?;
                tx.execute(
                    "DELETE FROM message_deletions WHERE message_id = ?1",
                    [&message_id],
                )?;
                report.abandoned += 1;
                continue;
            }
            // A row that is already gone or tombstoned has nothing left to
            // hide; drop the queue entry without reporting a give-back.
            if remote_state.as_deref() != Some("present") {
                tx.execute(
                    "DELETE FROM message_deletions WHERE message_id = ?1",
                    [&message_id],
                )?;
                continue;
            }
            let unread = !is_read.unwrap_or(false);
            if pop3 {
                // Before any body is dropped: `deleted_locally_at` is what
                // keeps the server copy from being fetched back into Inbox,
                // and the advance decision needs the stored body's verdict.
                Self::pop3_mark_deleted_locally_in(
                    &tx,
                    account_id,
                    &message_id,
                    body_state.as_deref() == Some("ready"),
                    &stamp,
                )?;
            }
            if permanent {
                if let Some(sha256) = tx
                    .query_row(
                        "SELECT raw_sha256 FROM message_bodies WHERE message_id = ?1",
                        [&message_id],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
                {
                    super::bodies::retire_blob_hashes(
                        &tx,
                        [sha256.as_str()],
                        "local_permanent_delete",
                        &stamp,
                    )?;
                }
                tx.execute(
                    "DELETE FROM message_bodies WHERE message_id = ?1",
                    [&message_id],
                )?;
                tx.execute(
                    "DELETE FROM message_parts WHERE message_id = ?1",
                    [&message_id],
                )?;
                tx.execute(
                    "UPDATE messages SET remote_state = 'deleted', updated_at = ?2
                     WHERE id = ?1 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)",
                    params![message_id, stamp],
                )?;
                if pop3 {
                    // The row is no longer MailX's copy of a server message:
                    // whether the server still holds one is the ledger's
                    // business, not this tombstone's.
                    tx.execute(
                        "UPDATE messages SET sync_link_state = 'detached'
                         WHERE id = ?1 AND sync_link_state = 'linked'",
                        [&message_id],
                    )?;
                }
                search_index::refresh_message(&tx, &message_id)?;
                tx.execute(
                    "DELETE FROM flag_changes WHERE message_id = ?1",
                    [&message_id],
                )?;
                super::moves::clear_archive(&tx, &message_id)?;
                tx.execute(
                    "UPDATE folders SET total_count = MAX(0, total_count - 1)
                     WHERE id = ?1",
                    [&folder_id],
                )?;
                tx.execute(
                    "DELETE FROM message_deletions WHERE message_id = ?1",
                    [&message_id],
                )?;
                report.deleted += 1;
                continue;
            }
            let Some(target_folder_id) = target_folder_id else {
                // `usable` already checked this; keep the guard for clarity.
                adjust_unread(&tx, &message_id, 1, true)?;
                tx.execute(
                    "DELETE FROM message_deletions WHERE message_id = ?1",
                    [&message_id],
                )?;
                report.abandoned += 1;
                continue;
            };
            let proxy_generation = i64::from(crate::mail::PROXY_GENERATION.get());
            let generation: i64 = tx.query_row(
                "SELECT COALESCE(NULLIF(t.uid_validity, 0), ?2)
                 FROM folders t WHERE t.id = ?1",
                params![target_folder_id, proxy_generation],
                |row| row.get(0),
            )?;
            let generation =
                u32::try_from(generation).map_err(|_| AppError::new(ErrorCode::Internal))?;
            let uid = super::folder_seq::allocate_next(
                &tx,
                &target_folder_id,
                crate::mail::Generation::new(generation),
            )?;
            tx.execute(
                "UPDATE messages SET folder_id = ?2, uid_validity = ?3, uid = ?4,
                        remote_state = 'present', updated_at = ?5
                 WHERE id = ?1",
                params![message_id, target_folder_id, generation, uid, stamp],
            )?;
            if pop3 {
                // It left the server's Inbox for a device-only folder; the
                // ledger remembers the server identity so it is not fetched
                // back, but this row is no longer its mirror.
                tx.execute(
                    "UPDATE messages SET sync_link_state = 'detached'
                     WHERE id = ?1 AND sync_link_state = 'linked'",
                    [&message_id],
                )?;
            }
            // `search_docs` has no folder column; list and search visibility
            // re-join the live message row, so a folder-only move needs no
            // index refresh.
            if source_role.as_deref() == Some("inbox") {
                super::moves::clear_archive(&tx, &message_id)?;
            }
            tx.execute(
                "DELETE FROM flag_changes WHERE message_id = ?1",
                [&message_id],
            )?;
            tx.execute(
                "UPDATE folders SET total_count = MAX(0, total_count - 1)
                 WHERE id = ?1",
                [&folder_id],
            )?;
            tx.execute(
                "UPDATE folders SET total_count = total_count + 1,
                        unread_count = unread_count + CASE WHEN ?2 THEN 0 ELSE 1 END
                 WHERE id = ?1",
                params![target_folder_id, !unread],
            )?;
            tx.execute(
                "DELETE FROM message_deletions WHERE message_id = ?1",
                [&message_id],
            )?;
            report.moved_to_trash += 1;
        }
        tx.commit()?;
        Ok(report)
    }

    /// When the account's next not-yet-started deletion falls due, if any.
    pub(crate) fn next_deletion_due(
        &self,
        account_id: &str,
    ) -> Result<Option<DateTime<Utc>>, AppError> {
        let next: Option<String> = self.db.query_row(
            "SELECT MIN(due_at) FROM message_deletions WHERE account_id = ?1 AND selected_id IS NULL AND started = 0",
            [account_id],
            |row| row.get(0),
        )?;
        next.as_deref().map(parse_timestamp).transpose()
    }

    /// Records that the server no longer has these messages where they were:
    /// each becomes a `deleted` tombstone, leaves the search index, and drops
    /// any flag change still waiting for it.
    pub(crate) fn finish_deletions(&mut self, message_ids: &[String]) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        let stamp = timestamp(Utc::now());
        for id in message_ids {
            // Only release this exact selection. Cascading the holds restores
            // their counts before we recheck membership in the same transaction.
            let labels = tx
                .prepare_cached("SELECT message_id FROM message_deletions WHERE selected_id=?1")?
                .query_map([id], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if tx.prepare_cached("DELETE FROM message_deletions WHERE message_id=?1 AND selected_id IS NULL
                AND EXISTS(SELECT 1 FROM messages m WHERE m.id=?1 AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                    AND m.folder_id=message_deletions.folder_id AND m.uid=message_deletions.uid
                    AND m.uid_validity=message_deletions.uid_validity AND m.mailbox_source_id=message_deletions.mailbox_source_id)")?.execute([id])?==0 {continue;}
            let mut confirmed = vec![id.clone()];
            if !labels.is_empty() {
                confirmed.extend(
                    tx.prepare_cached(
                        "SELECT sibling_id FROM message_object_links
                    WHERE message_id=?1 AND sibling_id IN (SELECT value FROM json_each(?2))",
                    )?
                    .query_map(params![id, super::encode(&labels)?], |r| {
                        r.get::<_, String>(0)
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?,
                );
            }
            for member in confirmed {
                if &member != id {
                    adjust_unread(&tx, &member, -1, false)?;
                }
                tx.prepare_cached(
                    "UPDATE messages SET remote_state='deleted',updated_at=?2
                    WHERE id=?1 AND remote_state='present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)",
                )?
                .execute(params![member, stamp])?;
                search_index::refresh_message(&tx, &member)?;
                tx.prepare_cached("DELETE FROM flag_changes WHERE message_id=?1")?
                    .execute([&member])?;
                super::snoozes::clear_orphaned_for_message(&tx, &member)?;
                super::set_aside::clear_orphaned_for_message(&tx, &member)?;
                super::reply_watches::clear_orphaned_for_message(&tx, &member)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Notes a failed try. Rows that have failed too often are given back to
    /// the user; the number given back is returned.
    pub(crate) fn deletion_attempt_failed(
        &mut self,
        message_ids: &[String],
    ) -> Result<u32, AppError> {
        let tx = self.db.transaction()?;
        let mut given_back = 0;
        for id in message_ids {
            let attempts: Option<u32> = tx
                .prepare_cached(
                    "UPDATE message_deletions SET attempts = attempts + 1
                     WHERE message_id = ?1 RETURNING attempts",
                )?
                .query_row([id], |row| row.get(0))
                .optional()?;
            if attempts.is_some_and(|attempts| attempts >= MAX_DELETION_ATTEMPTS) {
                adjust_unread(&tx, id, 1, false)?;
                tx.prepare_cached("DELETE FROM message_deletions WHERE message_id = ?1")?
                    .execute([id])?;
                given_back += 1;
            }
        }
        tx.commit()?;
        Ok(given_back)
    }

    /// Records how far copying these messages into Trash got. `Sent` must be
    /// stored before the copy goes out, so an answer lost to a broken
    /// connection, a quit or a power cut is never followed by a second copy:
    /// `Sent` is written with `synchronous=FULL`, while `Landed` and `NotSent`
    /// use normal WAL durability (leaving `Sent` on a crash is still safe).
    pub(crate) fn note_trash_copy(
        &mut self,
        message_ids: &[String],
        state: TrashCopy,
    ) -> Result<(), AppError> {
        if message_ids.is_empty() {
            return Ok(());
        }
        let write = |db: &mut rusqlite::Connection| -> Result<(), AppError> {
            let tx = db.transaction()?;
            for id in message_ids {
                tx.prepare_cached(
                    "UPDATE message_deletions SET trash_copy = ?2 WHERE message_id = ?1",
                )?
                .execute(params![id, state.column()])?;
            }
            tx.commit()?;
            Ok(())
        };
        if state == TrashCopy::Sent {
            super::migrations::with_durable_synchronous_mut(&mut self.db, write)
        } else {
            write(&mut self.db)
        }
    }

    /// Notes a try whose connection broke after a command went out, so its
    /// outcome is unknown. Unlike [`Self::deletion_attempt_failed`] nothing is
    /// given back here, since that round reports nothing; the next claim gives
    /// back the rows that reached the limit.
    pub(crate) fn deletion_interrupted(&mut self, message_ids: &[String]) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        for id in message_ids {
            tx.prepare_cached(
                "UPDATE message_deletions SET attempts = attempts + 1 WHERE message_id = ?1",
            )?
            .execute([id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Gives deletions back at once, for work the server cannot do at all.
    pub(crate) fn abandon_deletions(&mut self, message_ids: &[String]) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        for id in message_ids {
            // Only a row still waiting took the unread number away.
            if tx
                .prepare_cached("DELETE FROM message_deletions WHERE message_id = ?1")?
                .execute([id])?
                > 0
            {
                adjust_unread(&tx, id, 1, false)?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn sender_trash_count_sql(filter: &str) -> String {
    format!(
        "SELECT COUNT(*)
         FROM messages m INDEXED BY messages_by_sender
         CROSS JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
         CROSS JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
         WHERE lower(m.from_address) = ?1
           AND m.account_id = ?2
           AND m.remote_state = 'present'
           AND m.sync_link_state <> 'local_only'
           AND f.selectable = 1
           AND f.role NOT IN ('junk', 'trash', 'drafts', 'sent')
           AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
           AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
           AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id){filter}"
    )
}

pub(super) fn sender_trash_chunk_sql(filter: &str) -> String {
    format!(
        "SELECT m.id, m.account_id, m.mailbox_source_id, m.folder_id, f.origin,
                m.sync_link_state, m.uid_validity, m.uid
         FROM messages m INDEXED BY messages_by_sender
         CROSS JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
         CROSS JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
         WHERE lower(m.from_address) = ?1
           AND m.account_id = ?2
           AND m.remote_state = 'present'
           AND m.sync_link_state <> 'local_only'
           AND f.selectable = 1
           AND f.role NOT IN ('junk', 'trash', 'drafts', 'sent')
           AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
           AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
           AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id){filter}
         LIMIT ?3"
    )
}

pub(super) fn refresh_deletion_batch_due_at_sql() -> &'static str {
    "UPDATE message_deletions SET due_at = ?2 WHERE batch_id = ?1 AND started = 0"
}

pub(crate) struct SenderTrashTarget {
    pub(crate) account_id: String,
    pub(crate) sender_address: String,
    pub(crate) allow_remote_linked: bool,
    pub(crate) allow_other: bool,
}

impl Storage {
    /// Checks each target account's selectable Trash availability once upfront
    /// so chunked Trash scheduling never re-scans skipped no-Trash accounts.
    pub(crate) fn prepare_sender_trash_targets(
        &self,
        targets: &[(String, String)],
    ) -> Result<(Vec<SenderTrashTarget>, u32), AppError> {
        if targets.is_empty() {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let backends = self.account_backend_map()?;
        let mut account_caps: HashMap<String, (bool, bool)> = HashMap::new();
        let mut eligible = Vec::new();
        let mut skipped_no_trash_count = 0u32;

        for (account_id, sender_address) in targets {
            let lower = sender_address.trim().to_ascii_lowercase();
            if lower.is_empty() {
                continue;
            }
            let Some(backend_info) = backends.get(account_id) else {
                continue;
            };
            let (allow_remote_linked, allow_other) =
                if let Some(pair) = account_caps.get(account_id) {
                    *pair
                } else {
                    let source_id: Option<String> = self
                        .db
                        .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
                        .query_row([account_id], |row| row.get(0))
                        .optional()?;
                    let caps = backend_info.capabilities;
                    let (has_remote_trash, has_local_trash, has_any_trash) =
                        match source_id.as_deref() {
                            Some(src) => (
                                self.db
                                    .prepare_cached(
                                        "SELECT EXISTS(SELECT 1 FROM folders
                                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'trash'
                                   AND origin = 'remote' AND selectable = 1)",
                                    )?
                                    .query_row(params![account_id, src], |r| r.get::<_, bool>(0))?,
                                self.db
                                    .prepare_cached(
                                        "SELECT EXISTS(SELECT 1 FROM folders
                                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'trash'
                                   AND origin = 'local' AND selectable = 1)",
                                    )?
                                    .query_row(params![account_id, src], |r| r.get::<_, bool>(0))?,
                                self.db
                                    .prepare_cached(
                                        "SELECT EXISTS(SELECT 1 FROM folders
                                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'trash'
                                   AND selectable = 1)",
                                    )?
                                    .query_row(params![account_id, src], |r| r.get::<_, bool>(0))?,
                            ),
                            None => (false, false, false),
                        };
                    let remote_linked = if !caps.supports_server_delete {
                        !caps.supports_server_folders && has_any_trash
                    } else {
                        has_remote_trash
                    };
                    let other = if caps.supports_server_folders {
                        has_local_trash
                    } else {
                        has_any_trash
                    };
                    account_caps.insert(account_id.clone(), (remote_linked, other));
                    (remote_linked, other)
                };

            if !allow_remote_linked || !allow_other {
                let filter = match (allow_remote_linked, allow_other) {
                    (false, false) => "",
                    (false, true) => " AND f.origin = 'remote' AND m.sync_link_state = 'linked'",
                    (true, false) => {
                        " AND NOT (f.origin = 'remote' AND m.sync_link_state = 'linked')"
                    }
                    (true, true) => unreachable!(),
                };
                let count_sql = sender_trash_count_sql(filter);
                let skipped: i64 = self
                    .db
                    .prepare(&count_sql)?
                    .query_row(params![lower, account_id], |r| r.get(0))?;
                skipped_no_trash_count = skipped_no_trash_count
                    .saturating_add(u32::try_from(skipped.max(0)).unwrap_or(u32::MAX));
            }

            if allow_remote_linked || allow_other {
                eligible.push(SenderTrashTarget {
                    account_id: account_id.clone(),
                    sender_address: lower,
                    allow_remote_linked,
                    allow_other,
                });
            }
        }
        Ok((eligible, skipped_no_trash_count))
    }

    /// Schedules up to `limit` visible non-trash/junk/drafts/sent messages from
    /// eligible targets into each account's Trash folder under the shared
    /// `batch_id` inside one short write transaction. Returns
    /// `(changed_count, touched_account_ids, has_more)`.
    pub(crate) fn schedule_sender_trash_deletion_chunk(
        &mut self,
        targets: &[SenderTrashTarget],
        batch_id: &str,
        mark_read_on_trash: bool,
        now: DateTime<Utc>,
        delay: Duration,
        limit: usize,
    ) -> Result<(u32, Vec<String>, bool), AppError> {
        if targets.is_empty() || limit == 0 {
            return Ok((0, Vec::new(), false));
        }
        let backends = self.account_backend_map()?;
        let tx = self.db.transaction()?;
        let due_at = now + delay;
        let due_str = timestamp(due_at);
        let now_str = timestamp(now);
        let mut account_ids: Vec<String> = Vec::new();
        let mut changed_count = 0u32;
        let mut seen_msgs: HashSet<String> = HashSet::new();
        let mut has_more = false;

        type Row = (String, String, String, String, String, String, u32, u32);
        let mut rows: Vec<Row> = Vec::new();
        for target in targets {
            let remaining = limit.saturating_sub(rows.len());
            if remaining == 0 {
                has_more = true;
                break;
            }
            let filter = match (target.allow_remote_linked, target.allow_other) {
                (true, true) => "",
                (false, true) => " AND NOT (f.origin = 'remote' AND m.sync_link_state = 'linked')",
                (true, false) => " AND f.origin = 'remote' AND m.sync_link_state = 'linked'",
                (false, false) => continue,
            };
            let sql = sender_trash_chunk_sql(filter);
            let fetch_limit = i64::try_from(remaining.saturating_add(1)).unwrap_or(i64::MAX);
            let mut stmt = tx.prepare(&sql)?;
            let found = stmt.query_map(
                params![target.sender_address, target.account_id, fetch_limit],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )?;
            let mut seen_this_target = 0usize;
            for row in found {
                seen_this_target = seen_this_target.saturating_add(1);
                let item: Row = row?;
                if rows.len() >= limit {
                    has_more = true;
                    break;
                }
                if seen_msgs.insert(item.0.clone()) {
                    rows.push(item);
                }
            }
            if seen_this_target > remaining {
                has_more = true;
                break;
            }
        }

        let mut hidden: HashSet<String> = HashSet::new();
        for (id, account_id, source_id, folder_id, origin, sync_link_state, uid_validity, uid) in
            rows
        {
            if hidden.contains(&id) {
                continue;
            }
            let Some(backend_info) = backends.get(&account_id) else {
                continue;
            };
            let capabilities = backend_info.capabilities;
            let origin = crate::mail::FolderOrigin::from_db_str(&origin)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
            let sync_link = crate::mail::SyncLinkState::from_db_str(&sync_link_state)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
            let needs_server = capabilities.supports_server_delete
                && origin == crate::mail::FolderOrigin::Remote
                && sync_link == crate::mail::SyncLinkState::Linked;
            if !supports_server_delete_allowed(&capabilities, origin, sync_link) {
                continue;
            }
            let trash: Option<String> = if needs_server {
                tx.prepare_cached(
                    "SELECT id FROM folders
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'trash'
                       AND origin = 'remote' AND selectable = 1
                     ORDER BY remote_name LIMIT 1",
                )?
                .query_row(params![account_id, source_id], |row| row.get(0))
                .optional()?
            } else if capabilities.supports_server_folders {
                tx.prepare_cached(
                    "SELECT id FROM folders
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'trash'
                       AND origin = 'local' AND selectable = 1
                     ORDER BY remote_name LIMIT 1",
                )?
                .query_row(params![account_id, source_id], |row| row.get(0))
                .optional()?
            } else {
                tx.prepare_cached(
                    "SELECT id FROM folders
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'trash'
                       AND selectable = 1
                     ORDER BY (origin = 'local') DESC, remote_name LIMIT 1",
                )?
                .query_row(params![account_id, source_id], |row| row.get(0))
                .optional()?
            };
            let Some(trash_id) = trash else {
                continue;
            };
            if mark_read_on_trash {
                let _ =
                    super::flag_changes::mark_unread_message_in_tx(&tx, &backends, &id, &now_str)?;
            }
            let labels = if needs_server {
                tx.prepare_cached(
                    "SELECT l.sibling_id FROM message_object_links l
                     JOIN folders f ON f.id = l.sibling_folder_id
                     WHERE l.message_id = ?1 AND f.role <> 'trash'
                       AND NOT EXISTS(SELECT 1 FROM message_moves v WHERE v.message_id = l.sibling_id)
                       AND NOT EXISTS(SELECT 1 FROM message_deletions d WHERE d.message_id = l.sibling_id)",
                )?
                .query_map([&id], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
            } else {
                Vec::new()
            };
            tx.prepare_cached(
                "INSERT INTO message_deletions (
                    message_id, batch_id, account_id, mailbox_source_id, folder_id,
                    uid_validity, uid, target_folder_id, permanent, due_at, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?10)",
            )?
            .execute(params![
                id,
                batch_id,
                account_id,
                source_id,
                folder_id,
                uid_validity,
                uid,
                trash_id,
                due_str,
                now_str,
            ])?;
            for label in labels {
                tx.prepare_cached(
                    "INSERT INTO message_deletions(message_id, batch_id, account_id, mailbox_source_id, folder_id,
                        uid_validity, uid, target_folder_id, permanent, due_at, created_at, selected_id)
                     SELECT m.id, d.batch_id, d.account_id, d.mailbox_source_id, m.folder_id, m.uid_validity, m.uid,
                            d.target_folder_id, d.permanent, d.due_at, d.created_at, d.message_id
                     FROM messages m JOIN message_deletions d ON d.message_id = ?1 WHERE m.id = ?2",
                )?
                .execute(params![id, label])?;
                adjust_unread(&tx, &label, -1, false)?;
                hidden.insert(label);
            }
            adjust_unread(&tx, &id, -1, !needs_server)?;
            changed_count = changed_count.saturating_add(1);
            if !account_ids.contains(&account_id) {
                account_ids.push(account_id);
            }
        }
        tx.commit()?;
        Ok((changed_count, account_ids, has_more))
    }

    /// Refreshes `due_at` for all unstarted rows of a chunked deletion batch
    /// right before waking write-back workers so the full undo window starts
    /// after chunking completes rather than before chunk 1.
    pub(crate) fn refresh_deletion_batch_due_at(
        &mut self,
        batch_id: &str,
        due_at: DateTime<Utc>,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        tx.prepare_cached(refresh_deletion_batch_due_at_sql())?
            .execute(params![batch_id, timestamp(due_at)])?;
        tx.commit()?;
        Ok(())
    }
}

fn supports_server_delete_allowed(
    capabilities: &crate::accounts::backend::BackendCapabilities,
    origin: crate::mail::FolderOrigin,
    sync_link: crate::mail::SyncLinkState,
) -> bool {
    !(!capabilities.supports_server_delete
        && capabilities.supports_server_folders
        && origin == crate::mail::FolderOrigin::Remote
        && sync_link == crate::mail::SyncLinkState::Linked)
}

#[cfg(test)]
mod tests;
