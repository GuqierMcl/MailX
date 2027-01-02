//! Deletions waiting to be carried out on the server.
//!
//! Asking to delete hides the messages at once and schedules the server work
//! a few seconds later, so the user can still take it back. The account's
//! write-back worker claims due rows (after which undo is refused), moves them
//! into Trash or expunges them, and then turns each message into a `deleted`
//! tombstone. A deletion that cannot be done gives the message back.

use std::collections::HashSet;

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{OptionalExtension, Transaction, params};
use uuid::Uuid;

use super::{Storage, search_index};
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

impl Storage {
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
        let batch_id = Uuid::new_v4().to_string();
        let due_at = now + delay;
        let mut permanent_any = false;
        let mut account_ids: Vec<String> = Vec::new();
        let mut skipped_ids: Vec<String> = Vec::new();
        for id in ids {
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
                     WHERE m.id = ?1 AND m.remote_state = 'present' AND f.selectable = 1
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
                 WHERE d.batch_id = ?1",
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

    /// Claims the account's deletions that are due, so undo can no longer race
    /// the server. Rows the worker claimed before (a failed earlier round) come
    /// back too. Rows whose folder, Trash or server generation changed since
    /// they were scheduled, or that failed too often, can no longer be carried
    /// out and are given back; their count is returned alongside. Rows whose
    /// copy into Trash went out without an answer (`TrashCopy::Sent`) are still
    /// returned so the write-back layer can give them back without touching the
    /// folder while recording `ImapDeletionGivenBack::CopyUnconfirmed` with the
    /// server's advertised capabilities.
    pub(crate) fn claim_due_deletions(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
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
        );
        let rows: Vec<Row> = {
            let mut statement = tx.prepare(&format!(
                "SELECT d.message_id, d.folder_id, f.remote_name, d.uid_validity, d.uid, d.permanent,
                        t.remote_name, d.attempts, d.trash_copy,
                        (a.mailbox_source_id = d.mailbox_source_id AND f.selectable = 1
                         AND {generation_check}
                         AND d.attempts < {MAX_DELETION_ATTEMPTS}
                         AND (d.permanent = 1 OR (t.id IS NOT NULL AND t.selectable = 1))) AS usable
                 FROM message_deletions d
                 JOIN accounts a ON a.id = d.account_id
                 LEFT JOIN folders f_any ON f_any.id = d.folder_id
                 LEFT JOIN folders f ON f.id = d.folder_id AND f.account_id = d.account_id
                      AND f.mailbox_source_id = d.mailbox_source_id
                 LEFT JOIN folder_sync_cursors c ON c.folder_id = d.folder_id
                 LEFT JOIN folders t ON t.id = d.target_folder_id AND t.account_id = d.account_id
                      AND t.mailbox_source_id = d.mailbox_source_id
                 LEFT JOIN messages m ON m.id = d.message_id
                 WHERE d.account_id = ?1 AND (d.started = 1 OR d.due_at <= ?2)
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
                    ))
                })?
                .collect::<Result<_, _>>()?
        };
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
        ) in rows
        {
            let (true, Some(folder_remote_name)) = (usable, folder_name) else {
                adjust_unread(&tx, &message_id, 1, !supports_server_delete)?;
                tx.prepare_cached("DELETE FROM message_deletions WHERE message_id = ?1")?
                    .execute([&message_id])?;
                abandoned += 1;
                continue;
            };
            tx.prepare_cached("UPDATE message_deletions SET started = 1 WHERE message_id = ?1")?
                .execute([&message_id])?;
            due.push(PendingDeletion {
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
    pub(crate) fn execute_local_deletions(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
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
                        m.body_state
                 FROM message_deletions d
                 JOIN accounts a ON a.id = d.account_id
                 LEFT JOIN folders f_any ON f_any.id = d.folder_id
                 LEFT JOIN folders f ON f.id = d.folder_id AND f.account_id = d.account_id
                      AND f.mailbox_source_id = d.mailbox_source_id AND f.selectable = 1
                 LEFT JOIN folders t ON t.id = d.target_folder_id AND t.account_id = d.account_id
                      AND t.mailbox_source_id = d.mailbox_source_id AND t.selectable = 1
                      {target_origin_guard}
                 LEFT JOIN messages m ON m.id = d.message_id
                 WHERE d.account_id = ?1 AND (d.started = 1 OR d.due_at <= ?2)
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
                    ))
                })?
                .collect::<Result<_, _>>()?
        };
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
        ) in rows
        {
            if !usable {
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
                     WHERE id = ?1 AND remote_state = 'present'",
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
            "SELECT MIN(due_at) FROM message_deletions WHERE account_id = ?1 AND started = 0",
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
            let meta: Option<(String, String, Option<String>, Option<String>)> = tx
                .prepare_cached(
                    "SELECT m.account_id, m.mailbox_source_id, m.message_id_header, f.role
                     FROM messages m
                     LEFT JOIN folders f ON f.id = m.folder_id
                     WHERE m.id = ?1",
                )?
                .query_row([id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .optional()?;
            tx.prepare_cached(
                "UPDATE messages SET remote_state = 'deleted', updated_at = ?2
                 WHERE id = ?1 AND remote_state = 'present'",
            )?
            .execute(params![id, stamp])?;
            search_index::refresh_message(&tx, id)?;
            tx.prepare_cached("DELETE FROM flag_changes WHERE message_id = ?1")?
                .execute([id])?;
            tx.prepare_cached("DELETE FROM message_deletions WHERE message_id = ?1")?
                .execute([id])?;

            if let Some((account_id, source_id, Some(header), source_role)) = meta
                && !header.is_empty()
                && super::folders::account_uses_overlapping_label_folders(&tx, &account_id)?
            {
                let permanent_from_trash = source_role.as_deref() == Some("trash");
                let siblings: Vec<(String, bool)> = {
                    let query = if permanent_from_trash {
                        "SELECT m.id, EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                         FROM messages m
                         WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                           AND m.message_id_header = ?3 AND m.id <> ?4
                           AND m.remote_state = 'present'"
                    } else {
                        "SELECT m.id, EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                         FROM messages m
                         LEFT JOIN folders f ON f.id = m.folder_id
                         WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                           AND m.message_id_header = ?3 AND m.id <> ?4
                           AND m.remote_state = 'present'
                           AND COALESCE(f.role, '') <> 'trash'"
                    };
                    let mut stmt = tx.prepare_cached(query)?;
                    stmt.query_map(params![account_id, source_id, header, id], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
                };
                for (sibling_id, already_deleting) in siblings {
                    if !already_deleting {
                        adjust_unread(&tx, &sibling_id, -1, false)?;
                    }
                    tx.prepare_cached(
                        "UPDATE messages SET remote_state = 'deleted', updated_at = ?2
                         WHERE id = ?1 AND remote_state = 'present'",
                    )?
                    .execute(params![sibling_id, stamp])?;
                    search_index::refresh_message(&tx, &sibling_id)?;
                    tx.prepare_cached("DELETE FROM flag_changes WHERE message_id = ?1")?
                        .execute([&sibling_id])?;
                    tx.prepare_cached("DELETE FROM message_deletions WHERE message_id = ?1")?
                        .execute([&sibling_id])?;
                }
            }
            super::snoozes::clear_orphaned_for_message(&tx, id)?;
            super::set_aside::clear_orphaned_for_message(&tx, id)?;
            super::reply_watches::clear_orphaned_for_message(&tx, id)?;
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

#[cfg(test)]
mod tests;
