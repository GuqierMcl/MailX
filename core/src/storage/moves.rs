//! Moves to another folder of the same account.
//!
//! A move onto a server folder shows the messages in the target at once (lists
//! read `message_moves`) and schedules the server work a few seconds later, so
//! the user can still take it back. The messages row keeps its server location
//! in the source folder until the server confirms; then the account's
//! write-back worker rewrites the row to the new folder and UID, keeping its
//! local id and so every cache attached to it. A move that cannot be done
//! shows the message in its source folder again.
//!
//! A move into a local folder (the local container, or a POP3 account's own
//! Sent and Trash) has no server counterpart to wait for: the rows move in the
//! same transaction that accepted the request, keeping their ids, bodies,
//! conversations and search entries. See `docs/architecture/mail-move.md` and
//! §4.4 of `docs/architecture/local-first-mail-model.md`.

use std::collections::HashSet;

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{OptionalExtension, Transaction, params};
use uuid::Uuid;

use super::{Storage, search_index};
use crate::accounts::backend::MailBackend;
use crate::error::{AppError, ErrorCode};
use crate::mail::PROXY_GENERATION;

/// The most messages one request may move, as for deletions.
pub(crate) const MAX_MOVE_BATCH: usize = 500;

/// Rows still claimed by the worker after this many refused rounds are given
/// back to the user, as for deletions.
pub(crate) const MAX_MOVE_ATTEMPTS: u32 = 5;

pub(crate) enum MoveMode<'a> {
    All,
    Partial,
    /// Tool-layer move (`mail_move`): unconditionally requires a selectable
    /// ordinary filing target (`inbox`, `archive`, `other`, never `\All`,
    /// `trash`, or `junk`) while permitting recovery out of `trash` as well as
    /// moves from `inbox`/`archive`/`other`. When `source_folder_id` is `Some`,
    /// every message must also live in that exact folder.
    Tool {
        source_folder_id: Option<&'a str>,
    },
}

fn is_filing_folder(role: &str) -> bool {
    matches!(role, "inbox" | "archive" | "other")
}

fn is_tool_move_source_folder(role: &str) -> bool {
    matches!(role, "inbox" | "archive" | "other" | "trash")
}

/// What a move request turned into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScheduledMove {
    pub(crate) batch_id: String,
    /// When the worker may carry out a server move; `now` for a local one.
    pub(crate) due_at: DateTime<Utc>,
    pub(crate) account_id: String,
    /// Ids a `partial` request skipped, in input order.
    pub(crate) skipped_ids: Vec<String>,
    /// The messages already moved between local folders. Nothing waits for a
    /// worker, so the caller has no undo window to offer and no worker to wake.
    pub(crate) immediate: bool,
    /// Messages a POP3 restore brought back with no server copy left, counted
    /// at the time of the restore.
    pub(crate) server_copies_gone: u32,
}

/// A due move as the write-back worker needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingMove {
    pub(crate) message_id: String,
    pub(crate) folder_id: String,
    pub(crate) folder_remote_name: String,
    pub(crate) uid_validity: u32,
    pub(crate) uid: u32,
    pub(crate) target_folder_id: String,
    pub(crate) target_remote_name: String,
    /// The target generation and next UID read before the first attempt.
    pub(crate) target_uid_validity: Option<u32>,
    pub(crate) target_uid_next: Option<u32>,
    pub(crate) message_id_header: Option<String>,
    pub(crate) attempts: u32,
}

/// A message the server put at `uid` in the target generation `uid_validity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MoveLanding {
    pub(crate) message_id: String,
    pub(crate) uid_validity: u32,
    pub(crate) uid: u32,
}

fn timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse_timestamp(value: &str) -> Result<DateTime<Utc>, AppError> {
    DateTime::parse_from_rfc3339(value)
        .map(|at| at.with_timezone(&Utc))
        .map_err(|_| AppError::new(ErrorCode::Internal))
}

/// Carries an unread message's count from one folder to another. Only known
/// counts change, and none drops below zero.
fn shift_unread(
    tx: &Transaction<'_>,
    message_id: &str,
    from: &str,
    to: &str,
) -> Result<(), AppError> {
    let unread: bool = tx
        .prepare_cached("SELECT is_read = 0 FROM messages WHERE id = ?1")?
        .query_row([message_id], |row| row.get(0))
        .optional()?
        .unwrap_or(false);
    if !unread {
        return Ok(());
    }
    let mut update = tx.prepare_cached(
        "UPDATE folders SET unread_count = MAX(0, unread_count + ?2)
         WHERE id = ?1 AND synced_at <> ''",
    )?;
    for (folder, delta) in [(from, -1), (to, 1)] {
        update.execute(params![folder, delta])?;
    }
    Ok(())
}

/// Removes a move row and shows the message in its source folder again.
fn give_back(tx: &Transaction<'_>, message_id: &str) -> Result<bool, AppError> {
    let row: Option<(String, String)> = tx
        .prepare_cached(
            "SELECT folder_id, target_folder_id FROM message_moves WHERE message_id = ?1",
        )?
        .query_row([message_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((source, target)) = row else {
        return Ok(false);
    };
    shift_unread(tx, message_id, &target, &source)?;
    tx.prepare_cached("DELETE FROM message_moves WHERE message_id = ?1")?
        .execute([message_id])?;
    Ok(true)
}

/// Moves one row into a local folder of the same account, keeping its id.
///
/// The fresh UID comes from the target folder's `folder_seq`, so a local
/// folder never reuses a number; bodies, parts, conversations and search
/// entries key on the message id and stay exactly as they are. Mail linked to
/// a server becomes `detached`: this row no longer names the copy the server
/// keeps. POP3 mail filed into the account's Trash also records
/// `deleted_locally_at`, so a delete-on-server policy can act on it and the
/// ledger never treats it as mail still waiting in the server's inbox. Other
/// local folders need no ledger mark: the UIDL stays known, so the next round
/// does not fetch it again either.
/// The folders and roles one local move touches.
struct LocalMove<'a> {
    account_id: &'a str,
    message_id: &'a str,
    source_role: &'a str,
    target_folder_id: &'a str,
    target_role: &'a str,
}

fn move_into_local_folder(
    tx: &Transaction<'_>,
    movement: &LocalMove<'_>,
    pop3: bool,
    stamp: &str,
) -> Result<(), AppError> {
    let LocalMove {
        account_id,
        message_id,
        source_role,
        target_folder_id,
        target_role,
    } = *movement;
    let body_ready: Option<String> = tx
        .prepare_cached("SELECT body_state FROM messages WHERE id = ?1")?
        .query_row([message_id], |row| row.get(0))
        .optional()?;
    let uid = super::folder_seq::allocate_next(tx, target_folder_id, PROXY_GENERATION)?;
    tx.prepare_cached(
        "UPDATE messages
         SET folder_id = ?2, uid_validity = ?3, uid = ?4,
             sync_link_state = CASE WHEN sync_link_state = 'linked' THEN 'detached'
                                    ELSE sync_link_state END,
             updated_at = ?5
         WHERE id = ?1",
    )?
    .execute(params![
        message_id,
        target_folder_id,
        PROXY_GENERATION.get(),
        uid,
        stamp
    ])?;
    // Leaving or entering the inbox ends any local archive of it.
    if source_role == "inbox" || target_role == "inbox" {
        clear_archive(tx, message_id)?;
    }
    if target_role != "inbox" {
        super::snoozes::clear_orphaned_for_message(tx, message_id)?;
        super::set_aside::clear_orphaned_for_message(tx, message_id)?;
    }
    if matches!(target_role, "trash" | "junk" | "drafts") {
        super::reply_watches::clear_orphaned_for_message(tx, message_id)?;
    }
    if pop3 && target_role == "trash" {
        // The same rule a delete to Trash follows: mark the ledger so the
        // server copy is never fetched back, and advance the UIDL for a
        // delete-on-server policy only when the stored body allows it.
        Storage::pop3_mark_deleted_locally_in(
            tx,
            account_id,
            message_id,
            body_ready.as_deref() == Some("ready"),
            stamp,
        )?;
    }
    Ok(())
}

/// Mail moved into an inbox must show there, not as archived or snoozed on this device.
pub(super) fn clear_archive(tx: &Transaction<'_>, message_id: &str) -> Result<(), AppError> {
    tx.prepare_cached(
        "DELETE FROM message_archives WHERE (account_id, mailbox_source_id, archive_key) IN (
           SELECT m.account_id, m.mailbox_source_id,
                  CASE WHEN COALESCE(m.message_id_header, '') <> '' THEN 'm:' || m.message_id_header
                       ELSE 'i:' || m.id END
           FROM messages m WHERE m.id = ?1)",
    )?
    .execute([message_id])?;
    super::snoozes::clear_for_message(tx, message_id)?;
    super::set_aside::clear_for_message(tx, message_id)?;
    Ok(())
}

/// Brings a locally filed POP3 message back into the account's server Inbox,
/// keeping its id.
///
/// POP3 has no server-side move and nothing is sent: the row takes a fresh UID
/// from the Inbox's own allocator the way a fetch would, and bodies, parts,
/// conversations and search entries stay exactly as they are. The ledger
/// decides what the server still holds. A live row (`seen`, `fetched`,
/// `body_skipped`, `delete_pending`) means the server still lists the message:
/// the local-delete mark is cleared so a `keepForever` account never fetches it
/// a second time, and the row is `linked` again. A `delete_pending` row returns
/// to `fetched`, withdrawing the deletion the move into Trash had asked for; a
/// policy that deletes on its own terms (after fetch, after days) claims it
/// again next round, because that policy is still the user's choice. Any other
/// row (`delete_issued`, `deleted`, `gone`, or none) means the server has no
/// copy left: the row stays `detached` and only this device holds the mail.
/// Returns whether the server copy is gone.
fn restore_into_pop3_inbox(
    tx: &Transaction<'_>,
    account_id: &str,
    source_id: &str,
    message_id: &str,
    target_folder_id: &str,
    stamp: &str,
) -> Result<bool, AppError> {
    let uid = super::folder_seq::allocate_next(tx, target_folder_id, PROXY_GENERATION)?;
    let on_server = tx
        .prepare_cached(
            "UPDATE pop3_uidl_state SET
                deleted_locally_at = NULL,
                state = CASE WHEN state = 'delete_pending' THEN 'fetched' ELSE state END,
                delete_issued_at = CASE WHEN state = 'delete_pending' THEN NULL ELSE delete_issued_at END
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND message_id = ?3
               AND state IN ('seen', 'fetched', 'body_skipped', 'delete_pending')",
        )?
        .execute(params![account_id, source_id, message_id])?
        > 0;
    tx.prepare_cached(
        "UPDATE messages
         SET folder_id = ?2, uid_validity = ?3, uid = ?4,
             sync_link_state = CASE WHEN ?5 THEN 'linked' ELSE sync_link_state END,
             updated_at = ?6
         WHERE id = ?1",
    )?
    .execute(params![
        message_id,
        target_folder_id,
        PROXY_GENERATION.get(),
        uid,
        on_server,
        stamp
    ])?;
    // Back in the inbox, so it must show there and not as archived or snoozed.
    clear_archive(tx, message_id)?;
    Ok(!on_server)
}

impl Storage {
    /// Moves the messages to `target_folder_id` and, for a server folder,
    /// schedules the server work for `due_at`.
    ///
    /// The target must be a selectable, non-Drafts folder of the same account
    /// and server (`validation` otherwise; `notFound` when it is gone). A
    /// server folder needs a backend that can move mail there (`unsupported`
    /// for Exchange); a local folder moves at once and needs no server, so
    /// POP3 accounts and the local container take that path. A POP3 account's
    /// remote Inbox is the one server folder it can take mail back into: the
    /// restore from its local Trash lands there at once, as a fetch would.
    /// Every message must be visible, from the generation the cursor trusts,
    /// not waiting to be deleted or moved, outside Drafts and outside the
    /// target. Without `partial` any message that fails this fails the whole
    /// request; with it such messages are skipped and listed, and only when
    /// every one is skipped is the request refused.
    pub(crate) fn schedule_move(
        &mut self,
        message_ids: &[String],
        target_folder_id: &str,
        mode: MoveMode<'_>,
        now: DateTime<Utc>,
        delay: Duration,
    ) -> Result<ScheduledMove, AppError> {
        let mut seen: HashSet<&str> = HashSet::with_capacity(message_ids.len());
        let mut ids: Vec<&str> = Vec::with_capacity(message_ids.len());
        for id in message_ids {
            if seen.insert(id.as_str()) {
                ids.push(id);
            }
        }
        if ids.is_empty() || ids.len() > MAX_MOVE_BATCH {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let backends = self.account_backend_map()?;
        let tx = self.db.transaction()?;
        let target: Option<(String, String, String, bool, bool, String)> = tx
            .query_row(
                "SELECT f.account_id, f.mailbox_source_id, f.role, f.selectable,
                        EXISTS (SELECT 1 FROM json_each(f.attributes) WHERE lower(value) IN ('\\all', '\\allmail')),
                        f.origin
                 FROM folders f JOIN accounts a ON a.id = f.account_id
                      AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1",
                [target_folder_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            account_id,
            source_id,
            target_role,
            selectable,
            target_is_all_mail,
            target_origin,
        )) = target
        else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let dispatch = backends
            .get(&account_id)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        // A local folder has no server side, so there is no server move to
        // require. Only a backend that owns local folders may file mail into
        // one; an IMAP or Exchange account keeps the server path. A POP3
        // account's only server folder is its Inbox, and the only move onto
        // it is the restore from the account's local Trash: POP3 has no
        // server move, so the row lands there the way a fetch would have.
        let local_target = target_origin == crate::mail::FolderOrigin::Local.as_db_str();
        let pop3_restore = !local_target && dispatch.backend == MailBackend::Pop3;
        if local_target {
            if !matches!(dispatch.backend, MailBackend::Pop3 | MailBackend::Local) {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
        } else if pop3_restore {
            if target_role != "inbox" {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
        } else if !dispatch.capabilities.supports_server_move {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        if !selectable || target_role == "drafts" {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let partial = matches!(mode, MoveMode::Partial);
        if matches!(mode, MoveMode::Tool { .. })
            && (!is_filing_folder(&target_role) || target_is_all_mail)
        {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let batch_id = Uuid::new_v4().to_string();
        let due_at = now + delay;
        let stamp = timestamp(now);
        let mut skipped_ids: Vec<String> = Vec::new();
        let mut server_copies_gone = 0;
        // Folders whose counts a local move changed, read from their rows after.
        let mut touched: HashSet<String> = HashSet::new();
        let mut scheduled = 0;
        for id in ids {
            let row: Option<(String, String, String, String, u32, u32, bool)> = tx
                .prepare_cached(
                    "SELECT m.account_id, m.mailbox_source_id, m.folder_id, f.role, m.uid_validity, m.uid,
                            EXISTS (SELECT 1 FROM json_each(f.attributes) WHERE lower(value) IN ('\\all', '\\allmail'))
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
                    ))
                })
                .optional()?;
            let Some((
                message_account,
                message_source,
                folder_id,
                role,
                uid_validity,
                uid,
                source_is_all_mail,
            )) = row
            else {
                if partial {
                    skipped_ids.push(id.to_owned());
                    continue;
                }
                return Err(AppError::new(ErrorCode::NotFound));
            };
            // Moving between accounts is copying plus deleting, which this
            // does not do; the caller asked for something impossible.
            if message_account != account_id || message_source != source_id {
                return Err(AppError::new(ErrorCode::Validation));
            }
            match mode {
                MoveMode::Tool { source_folder_id } => {
                    if let Some(expected) = source_folder_id
                        && folder_id != expected
                    {
                        return Err(AppError::new(ErrorCode::Validation));
                    }
                    if !is_tool_move_source_folder(&role) || source_is_all_mail {
                        return Err(AppError::new(ErrorCode::Unsupported));
                    }
                }
                MoveMode::All | MoveMode::Partial => {}
            }
            if folder_id == target_folder_id || role == "drafts" {
                if partial {
                    skipped_ids.push(id.to_owned());
                    continue;
                }
                return Err(AppError::new(ErrorCode::Validation));
            }
            if local_target {
                move_into_local_folder(
                    &tx,
                    &LocalMove {
                        account_id: &account_id,
                        message_id: id,
                        source_role: &role,
                        target_folder_id,
                        target_role: &target_role,
                    },
                    dispatch.backend == MailBackend::Pop3,
                    &stamp,
                )?;
                touched.insert(folder_id);
                touched.insert(target_folder_id.to_owned());
                scheduled += 1;
                continue;
            }
            if pop3_restore {
                if restore_into_pop3_inbox(
                    &tx,
                    &account_id,
                    &source_id,
                    id,
                    target_folder_id,
                    &stamp,
                )? {
                    server_copies_gone += 1;
                }
                touched.insert(folder_id);
                touched.insert(target_folder_id.to_owned());
                scheduled += 1;
                continue;
            }
            tx.prepare_cached(
                "INSERT INTO message_moves (
                    message_id, batch_id, account_id, mailbox_source_id, folder_id,
                    uid_validity, uid, target_folder_id, due_at, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?
            .execute(params![
                id,
                batch_id,
                account_id,
                source_id,
                folder_id,
                uid_validity,
                uid,
                target_folder_id,
                timestamp(due_at),
                stamp,
            ])?;
            shift_unread(&tx, id, &folder_id, target_folder_id)?;
            if target_role == "inbox" {
                clear_archive(&tx, id)?;
            }
            scheduled += 1;
        }
        if scheduled == 0 {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        // A local move is already done: both folders' counts come from the
        // rows they now hold.
        for folder_id in &touched {
            super::sequenced::recount_folder(&tx, folder_id, &stamp)?;
        }
        tx.commit()?;
        Ok(ScheduledMove {
            batch_id,
            due_at: if local_target || pop3_restore {
                now
            } else {
                due_at
            },
            account_id,
            skipped_ids,
            immediate: local_target || pop3_restore,
            server_copies_gone,
        })
    }

    /// Takes back a move the worker has not started, showing its messages in
    /// their source folder again. Returns the account touched. A batch already
    /// running is refused (`alreadyMoving`); one that is gone reads as missing.
    pub(crate) fn cancel_move(&mut self, batch_id: &str) -> Result<String, AppError> {
        self.cancel_move_for_accounts(batch_id, |_| true)
            .map(|(account_id, _)| account_id)
    }

    /// Like [`Self::cancel_move`], but also enforces an account-scope predicate
    /// before inspecting `started` (so out-of-scope batches report `notFound`)
    /// and returns the restored `message_id` list alongside the owning account.
    pub(crate) fn cancel_move_for_accounts(
        &mut self,
        batch_id: &str,
        allowed: impl Fn(&str) -> bool,
    ) -> Result<(String, Vec<String>), AppError> {
        let tx = self.db.transaction()?;
        let rows: Vec<(String, String, bool)> = {
            let mut statement = tx.prepare(
                "SELECT message_id, account_id, started FROM message_moves WHERE batch_id = ?1",
            )?;
            statement
                .query_map([batch_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<Result<_, _>>()?
        };
        let Some((_, account_id, _)) = rows.first().cloned() else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if rows.iter().any(|(_, acct, _)| !allowed(acct)) {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        // All or nothing, as for deletions.
        if rows.iter().any(|(_, _, started)| *started) {
            return Err(AppError::new(ErrorCode::AlreadyMoving));
        }
        let mut restored_ids = Vec::with_capacity(rows.len());
        for (message_id, _, _) in rows {
            give_back(&tx, &message_id)?;
            restored_ids.push(message_id);
        }
        tx.commit()?;
        Ok((account_id, restored_ids))
    }

    /// Claims the account's moves that are due, so undo can no longer race
    /// the server. Rows claimed in an earlier, failed round come back too.
    /// Rows whose folders, server or generation changed since they were
    /// scheduled can no longer be carried out and are given back; their count
    /// is returned alongside.
    pub(crate) fn claim_due_moves(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(Vec<PendingMove>, u32), AppError> {
        let tx = self.db.transaction()?;
        type Row = (
            String,
            String,
            Option<String>,
            u32,
            u32,
            String,
            Option<String>,
            Option<u32>,
            Option<u32>,
            Option<String>,
            u32,
            bool,
        );
        let rows: Vec<Row> = {
            let mut statement = tx.prepare(
                "SELECT v.message_id, v.folder_id, f.remote_name, v.uid_validity, v.uid,
                        v.target_folder_id, t.remote_name,
                        v.target_uid_validity, v.target_uid_next, m.message_id_header, v.attempts,
                        (a.mailbox_source_id = v.mailbox_source_id AND f.selectable = 1
                         AND c.uid_validity = v.uid_validity AND t.selectable = 1
                         AND t.mailbox_source_id = v.mailbox_source_id
                         AND m.folder_id = v.folder_id AND m.uid_validity = v.uid_validity
                         AND m.uid = v.uid) AS usable
                 FROM message_moves v
                 JOIN accounts a ON a.id = v.account_id
                 JOIN messages m ON m.id = v.message_id
                 LEFT JOIN folders f ON f.id = v.folder_id
                 LEFT JOIN folder_sync_cursors c ON c.folder_id = v.folder_id
                 LEFT JOIN folders t ON t.id = v.target_folder_id
                 WHERE v.account_id = ?1 AND (v.started = 1 OR v.due_at <= ?2)
                 ORDER BY v.due_at, v.folder_id, v.uid",
            )?;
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
                        row.get(9)?,
                        row.get(10)?,
                        row.get::<_, Option<bool>>(11)?.unwrap_or(false),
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
            target_folder_id,
            target_name,
            target_uid_validity,
            target_uid_next,
            message_id_header,
            attempts,
            usable,
        ) in rows
        {
            let (true, Some(folder_remote_name), Some(target_remote_name)) =
                (usable, folder_name, target_name)
            else {
                give_back(&tx, &message_id)?;
                abandoned += 1;
                continue;
            };
            tx.prepare_cached("UPDATE message_moves SET started = 1 WHERE message_id = ?1")?
                .execute([&message_id])?;
            due.push(PendingMove {
                message_id,
                folder_id,
                folder_remote_name,
                uid_validity,
                uid,
                target_folder_id,
                target_remote_name,
                target_uid_validity,
                target_uid_next,
                message_id_header,
                attempts,
            });
        }
        tx.commit()?;
        Ok((due, abandoned))
    }

    /// When the account's next not-yet-started move falls due, if any.
    pub(crate) fn next_move_due(
        &self,
        account_id: &str,
    ) -> Result<Option<DateTime<Utc>>, AppError> {
        let next: Option<String> = self.db.query_row(
            "SELECT MIN(due_at) FROM message_moves WHERE account_id = ?1 AND started = 0",
            [account_id],
            |row| row.get(0),
        )?;
        next.as_deref().map(parse_timestamp).transpose()
    }

    /// Records the target generation and next UID read before the first
    /// server attempt. Rows that already have them keep theirs: a retry must
    /// look from where the first attempt started.
    pub(crate) fn note_move_target(
        &mut self,
        message_ids: &[String],
        uid_validity: u32,
        uid_next: Option<u32>,
    ) -> Result<(), AppError> {
        if message_ids.is_empty() {
            return Ok(());
        }
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            for id in message_ids {
                tx.prepare_cached(
                    "UPDATE message_moves SET target_uid_validity = ?2, target_uid_next = ?3
                     WHERE message_id = ?1 AND target_uid_validity IS NULL",
                )?
                .execute(params![
                    id,
                    uid_validity,
                    uid_next.filter(|next| *next > 0)
                ])?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Records what the server did. Each landing rewrites the message row to
    /// its new folder and UID under the same local id; a copy the header sync
    /// already stored at that place is replaced. A landing in a generation the
    /// target's cursor does not hold, and every message in `lost` (moved, but
    /// its new UID is unknown), becomes a `deleted` tombstone instead: the
    /// header sync then brings the moved copy in as a new message.
    pub(crate) fn finish_moves(
        &mut self,
        landed: &[MoveLanding],
        lost: &[String],
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        let stamp = timestamp(Utc::now());
        let mut tombstones: Vec<&str> = lost.iter().map(String::as_str).collect();
        for landing in landed {
            let target: Option<(String, String, Option<u32>)> = tx
                .prepare_cached(
                    "SELECT v.target_folder_id, t.role, c.uid_validity FROM message_moves v
                     JOIN folders t ON t.id = v.target_folder_id
                     LEFT JOIN folder_sync_cursors c ON c.folder_id = v.target_folder_id
                     WHERE v.message_id = ?1",
                )?
                .query_row([&landing.message_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .optional()?;
            let Some((target_folder, role, cursor_validity)) = target else {
                continue;
            };
            if cursor_validity != Some(landing.uid_validity) {
                tombstones.push(&landing.message_id);
                continue;
            }
            // The header sync may have stored the moved copy before this
            // write; this row carries the caches, so it takes that place.
            tx.prepare_cached(
                "DELETE FROM messages WHERE folder_id = ?1 AND uid_validity = ?2 AND uid = ?3 AND id <> ?4",
            )?
            .execute(params![
                target_folder,
                landing.uid_validity,
                landing.uid,
                landing.message_id
            ])?;
            tx.prepare_cached(
                "UPDATE messages SET folder_id = ?2, uid_validity = ?3, uid = ?4,
                        remote_state = 'present', updated_at = ?5
                 WHERE id = ?1",
            )?
            .execute(params![
                landing.message_id,
                target_folder,
                landing.uid_validity,
                landing.uid,
                stamp
            ])?;
            if role == "inbox" {
                clear_archive(&tx, &landing.message_id)?;
            }
            tx.prepare_cached("DELETE FROM message_moves WHERE message_id = ?1")?
                .execute([&landing.message_id])?;
            if role != "inbox" {
                super::snoozes::clear_orphaned_for_message(&tx, &landing.message_id)?;
                super::set_aside::clear_orphaned_for_message(&tx, &landing.message_id)?;
            }
            if matches!(role.as_str(), "trash" | "junk" | "drafts") {
                super::reply_watches::clear_orphaned_for_message(&tx, &landing.message_id)?;
            }
            search_index::refresh_message(&tx, &landing.message_id)?;
        }
        for id in tombstones {
            if tx
                .prepare_cached("DELETE FROM message_moves WHERE message_id = ?1")?
                .execute([id])?
                == 0
            {
                continue;
            }
            tx.prepare_cached(
                "UPDATE messages SET remote_state = 'deleted', updated_at = ?2
                 WHERE id = ?1 AND remote_state = 'present'",
            )?
            .execute(params![id, stamp])?;
            search_index::refresh_message(&tx, id)?;
            tx.prepare_cached("DELETE FROM flag_changes WHERE message_id = ?1")?
                .execute([id])?;
            super::snoozes::clear_orphaned_for_message(&tx, id)?;
            super::set_aside::clear_orphaned_for_message(&tx, id)?;
            super::reply_watches::clear_orphaned_for_message(&tx, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Notes a refused try. Rows refused too often are given back; the
    /// number given back is returned.
    pub(crate) fn move_attempt_failed(&mut self, message_ids: &[String]) -> Result<u32, AppError> {
        let tx = self.db.transaction()?;
        let mut given_back = 0;
        for id in message_ids {
            let attempts: Option<u32> = tx
                .prepare_cached(
                    "UPDATE message_moves SET attempts = attempts + 1
                     WHERE message_id = ?1 RETURNING attempts",
                )?
                .query_row([id], |row| row.get(0))
                .optional()?;
            if attempts.is_some_and(|attempts| attempts >= MAX_MOVE_ATTEMPTS) && give_back(&tx, id)?
            {
                given_back += 1;
            }
        }
        tx.commit()?;
        Ok(given_back)
    }

    /// Gives moves back at once, for work the server cannot do at all.
    pub(crate) fn abandon_moves(&mut self, message_ids: &[String]) -> Result<u32, AppError> {
        let tx = self.db.transaction()?;
        let mut given_back = 0;
        for id in message_ids {
            if give_back(&tx, id)? {
                given_back += 1;
            }
        }
        tx.commit()?;
        Ok(given_back)
    }
}

#[cfg(test)]
mod tests;
