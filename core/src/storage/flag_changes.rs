//! Read and starred changes the user made, kept locally and written back to the
//! server later. The local copy is authoritative for as long as a change is
//! waiting, so a sync round that still sees the old server value never makes a
//! toggle snap back.
use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{OptionalExtension, Transaction, params, params_from_iter, types::Value};

use super::Storage;
use super::archives::ArchiveEffects;
use super::messages::{
    archived_sql, blocked_sql, set_aside_sql, snoozed_sql, verification_code_cutoff,
};
use crate::mail::{FolderRole, MarkReadScope};
use crate::{AppError, ErrorCode};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Flag {
    Seen,
    Flagged,
    Answered,
    Forwarded,
}

impl Flag {
    fn name(self) -> &'static str {
        match self {
            Self::Seen => "seen",
            Self::Flagged => "flagged",
            Self::Answered => "answered",
            Self::Forwarded => "forwarded",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "seen" => Some(Self::Seen),
            "flagged" => Some(Self::Flagged),
            "answered" => Some(Self::Answered),
            "forwarded" => Some(Self::Forwarded),
            _ => None,
        }
    }

    /// The IMAP flag as it appears on the wire.
    pub(crate) fn imap(self) -> &'static str {
        match self {
            Self::Seen => "\\Seen",
            Self::Flagged => "\\Flagged",
            Self::Answered => "\\Answered",
            Self::Forwarded => "$Forwarded",
        }
    }
}

/// A change that kept failing this often is left alone until the user acts on
/// that message again (which resets the count), instead of retrying every few
/// minutes. It then no longer holds its folder's unread number either.
pub(crate) const MAX_ATTEMPTS: u32 = 12;

/// Where a message lives on the server, enough to address it in a new session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingChange {
    pub message_id: String,
    pub account_id: String,
    pub mailbox_source_id: String,
    pub folder_id: String,
    pub remote_name: String,
    pub uid_validity: u32,
    pub uid: u32,
    pub flag: Flag,
    pub wanted: bool,
    pub attempts: u32,
    /// Whether the server said (or is known) to store this flag in that folder.
    pub folder_can_flag: Option<bool>,
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// What a local change turned out to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalChange {
    /// The message already had this value; nothing to record.
    Unchanged,
    /// Stored as pending; a worker will write it back.
    Queued,
    /// Stored for good on this device only: the folder cannot keep this flag.
    LocalOnly,
}

/// Per-message results for a batch flag change at the storage layer.
#[derive(Clone, Debug)]
pub(crate) struct BatchFlagItemResult {
    pub email_id: String,
    pub is_read: Option<Result<LocalChange, AppError>>,
    pub is_starred: Option<Result<LocalChange, AppError>>,
}

/// Result of applying a batch of read / starred changes in a single transaction.
#[derive(Clone, Debug)]
pub(crate) struct BatchFlagOutcome {
    pub results: Vec<BatchFlagItemResult>,
    pub affected: ArchiveEffects,
    pub wake: BTreeSet<String>,
}

#[allow(clippy::too_many_arguments)]
fn apply_flag_in_tx(
    tx: &Transaction<'_>,
    account_id: &str,
    message_id: &str,
    flag: Flag,
    current: bool,
    wanted: bool,
    effective_folder_id: &str,
    folder_can_flag: Option<bool>,
    supports_writeback: bool,
    owns_count: bool,
    timestamp: &str,
) -> Result<LocalChange, AppError> {
    if current == wanted {
        return Ok(LocalChange::Unchanged);
    }
    let update_sql = match flag {
        Flag::Seen => "UPDATE messages SET is_read = ?2, updated_at = ?3 WHERE id = ?1",
        Flag::Flagged => "UPDATE messages SET is_flagged = ?2, updated_at = ?3 WHERE id = ?1",
        Flag::Answered => "UPDATE messages SET is_replied = ?2, updated_at = ?3 WHERE id = ?1",
        Flag::Forwarded => "UPDATE messages SET is_forwarded = ?2, updated_at = ?3 WHERE id = ?1",
    };
    tx.prepare_cached(update_sql)?
        .execute(params![message_id, wanted, timestamp])?;
    // The folder's unread number follows at once, in the same transaction, so
    // the sidebar and the list never disagree. Only a known count is touched:
    // an unknown one stays unknown instead of being invented.
    if flag == Flag::Seen {
        tx.prepare_cached(
            "UPDATE folders SET unread_count = MAX(0, unread_count + ?2)
             WHERE id = ?1 AND (?3 OR synced_at <> '')",
        )?
        .execute(params![
            effective_folder_id,
            if wanted { -1 } else { 1 },
            owns_count
        ])?;
    }
    if !supports_writeback {
        // The local row is the whole truth for this account. Any earlier
        // queued change is obsolete rather than waiting forever.
        tx.prepare_cached("DELETE FROM flag_changes WHERE message_id = ?1")?
            .execute([message_id])?;
        return Ok(LocalChange::LocalOnly);
    }
    // The starred flag on a folder known not to keep it is final right away.
    let local_only = flag == Flag::Flagged && folder_can_flag == Some(false);
    tx.prepare_cached(
        "INSERT INTO flag_changes (message_id, flag, wanted, state, attempts, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 0, ?5, ?5)
         ON CONFLICT (message_id, flag) DO UPDATE SET
            wanted = excluded.wanted, state = excluded.state, attempts = 0,
            updated_at = excluded.updated_at",
    )?
    .execute(params![
        message_id,
        flag.name(),
        wanted,
        if local_only { "local" } else { "pending" },
        timestamp
    ])?;
    if !local_only && super::folders::account_uses_overlapping_label_folders(tx, account_id)? {
        propagate_overlapping_label_flag_in_tx(
            tx, account_id, message_id, flag, wanted, owns_count, timestamp,
        )?;
    }
    Ok(if local_only {
        LocalChange::LocalOnly
    } else {
        LocalChange::Queued
    })
}

/// Optimistically mirrors a local `\Seen` / `\Flagged` change across sibling
/// label copies of the same `(account_id, mailbox_source_id, message_id_header)`
/// without queueing redundant server writebacks.
fn propagate_overlapping_label_flag_in_tx(
    tx: &Transaction<'_>,
    account_id: &str,
    message_id: &str,
    flag: Flag,
    wanted: bool,
    owns_count: bool,
    timestamp: &str,
) -> Result<(), AppError> {
    let identity: Option<(String, Option<String>)> = tx
        .prepare_cached("SELECT mailbox_source_id, message_id_header FROM messages WHERE id = ?1")?
        .query_row([message_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((source_id, Some(header))) = identity else {
        return Ok(());
    };
    if header.is_empty() {
        return Ok(());
    }
    let siblings: Vec<(String, String)> = {
        let query = match flag {
            Flag::Seen => {
                "SELECT m.id,
                        COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
                 FROM messages m
                 WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                   AND m.message_id_header = ?3 AND m.id <> ?4 AND m.hidden = 0
                   AND m.remote_state = 'present' AND m.is_read <> ?5
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                   AND NOT EXISTS (SELECT 1 FROM flag_changes c WHERE c.message_id = m.id AND c.flag = 'seen' AND c.state = 'local')"
            }
            Flag::Flagged => {
                "SELECT m.id,
                        COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
                 FROM messages m
                 WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                   AND m.message_id_header = ?3 AND m.id <> ?4 AND m.hidden = 0
                   AND m.remote_state = 'present' AND m.is_flagged <> ?5
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                   AND NOT EXISTS (SELECT 1 FROM flag_changes c WHERE c.message_id = m.id AND c.flag = 'flagged' AND c.state = 'local')"
            }
            Flag::Answered => {
                "SELECT m.id,
                        COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
                 FROM messages m
                 WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                   AND m.message_id_header = ?3 AND m.id <> ?4 AND m.hidden = 0
                   AND m.remote_state = 'present' AND m.is_replied <> ?5
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                   AND NOT EXISTS (SELECT 1 FROM flag_changes c WHERE c.message_id = m.id AND c.flag = 'answered' AND c.state = 'local')"
            }
            Flag::Forwarded => {
                "SELECT m.id,
                        COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
                 FROM messages m
                 WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                   AND m.message_id_header = ?3 AND m.id <> ?4 AND m.hidden = 0
                   AND m.remote_state = 'present' AND m.is_forwarded <> ?5
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                   AND NOT EXISTS (SELECT 1 FROM flag_changes c WHERE c.message_id = m.id AND c.flag = 'forwarded' AND c.state = 'local')"
            }
        };
        let mut stmt = tx.prepare_cached(query)?;
        stmt.query_map(
            params![account_id, source_id, header, message_id, wanted],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
        .collect::<Result<Vec<_>, _>>()?
    };
    // Any pending server writeback on a sibling copy for the same flag is now
    // superseded by the user's newer intent on `message_id`.
    tx.prepare_cached(
        "DELETE FROM flag_changes
         WHERE flag = ?5 AND state = 'pending' AND message_id <> ?4
           AND message_id IN (
               SELECT id FROM messages
               WHERE account_id = ?1 AND mailbox_source_id = ?2
                 AND message_id_header = ?3
           )",
    )?
    .execute(params![
        account_id,
        source_id,
        header,
        message_id,
        flag.name()
    ])?;
    if siblings.is_empty() {
        return Ok(());
    }
    let update_sql = match flag {
        Flag::Seen => "UPDATE messages SET is_read = ?2, updated_at = ?3 WHERE id = ?1",
        Flag::Flagged => "UPDATE messages SET is_flagged = ?2, updated_at = ?3 WHERE id = ?1",
        Flag::Answered => "UPDATE messages SET is_replied = ?2, updated_at = ?3 WHERE id = ?1",
        Flag::Forwarded => "UPDATE messages SET is_forwarded = ?2, updated_at = ?3 WHERE id = ?1",
    };
    let mut update_stmt = tx.prepare_cached(update_sql)?;
    let mut count_stmt = if flag == Flag::Seen {
        Some(tx.prepare_cached(
            "UPDATE folders SET unread_count = MAX(0, unread_count + ?2)
             WHERE id = ?1 AND (?3 OR synced_at <> '')",
        )?)
    } else {
        None
    };
    for (sibling_id, sibling_folder_id) in siblings {
        update_stmt.execute(params![sibling_id, wanted, timestamp])?;
        if let Some(stmt) = count_stmt.as_mut() {
            stmt.execute(params![
                sibling_folder_id,
                if wanted { -1 } else { 1 },
                owns_count
            ])?;
        }
    }
    Ok(())
}

/// Marks a single visible unread message read inside an existing transaction,
/// updating its effective folder's unread count and queueing server writeback
/// when supported. Returns the account id to wake when queued.
pub(super) fn mark_unread_message_in_tx(
    tx: &Transaction<'_>,
    backends: &HashMap<String, super::AccountBackend>,
    message_id: &str,
    timestamp: &str,
) -> Result<Option<(String, LocalChange)>, AppError> {
    let Some((
        account_id,
        cur_read,
        _cur_flagged,
        _cur_replied,
        _cur_forwarded,
        folder_can_flag,
        folder_origin,
        sync_link_state,
        effective_folder_id,
    )) = lookup_flag_target(tx, message_id)?
    else {
        return Ok(None);
    };
    if cur_read {
        return Ok(None);
    }
    let folder_origin = crate::mail::FolderOrigin::from_db_str(&folder_origin)
        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
    let sync_link = crate::mail::SyncLinkState::from_db_str(&sync_link_state)
        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
    let capabilities = backends
        .get(&account_id)
        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?
        .capabilities;
    let supports_writeback = folder_origin == crate::mail::FolderOrigin::Remote
        && sync_link == crate::mail::SyncLinkState::Linked
        && capabilities.supports_flag_writeback;
    let owns_count =
        folder_origin == crate::mail::FolderOrigin::Local || !capabilities.supports_flag_writeback;
    let change = apply_flag_in_tx(
        tx,
        &account_id,
        message_id,
        Flag::Seen,
        cur_read,
        true,
        &effective_folder_id,
        folder_can_flag,
        supports_writeback,
        owns_count,
        timestamp,
    )?;
    Ok(Some((account_id, change)))
}

const VISIBLE_FLAG_TARGET_SQL: &str = "SELECT m.account_id, m.is_read, m.is_flagged, m.is_replied, m.is_forwarded, f.can_flag, f.origin, m.sync_link_state,
        COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
 FROM messages m
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
      AND f.mailbox_source_id = m.mailbox_source_id
 WHERE m.id = ?1 AND m.remote_state = 'present' AND m.hidden = 0 AND f.selectable = 1
   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)";

type VisibleFlagTargetRow = (
    String,
    bool,
    bool,
    bool,
    bool,
    Option<bool>,
    String,
    String,
    String,
);

fn lookup_flag_target(
    tx: &Transaction<'_>,
    message_id: &str,
) -> Result<Option<VisibleFlagTargetRow>, AppError> {
    let mut stmt = tx.prepare_cached(VISIBLE_FLAG_TARGET_SQL)?;
    stmt.query_row([message_id], |row| {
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
        ))
    })
    .optional()
    .map_err(AppError::from)
}

/// Marks the source message (and any sibling copies sharing its Message-ID in
/// the same account) as replied or forwarded when an outbox send is accepted,
/// queueing server write-back when the backend supports it.
pub(super) fn record_accepted_draft_response(
    tx: &rusqlite::Connection,
    account_id: &str,
    draft_id: &str,
    timestamp: &str,
) -> Result<(Vec<String>, bool), AppError> {
    let draft: Option<(String, Option<String>, Option<String>, bool)> = tx
        .query_row(
            "SELECT kind, source_email_id, in_reply_to, thread_detached FROM drafts WHERE id = ?1 AND account_id = ?2",
            params![draft_id, account_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((kind, source_email_id, in_reply_to, thread_detached)) = draft else {
        return Ok((Vec::new(), false));
    };
    if thread_detached && matches!(kind.as_str(), "reply" | "replyAll") {
        return Ok((Vec::new(), false));
    }
    let flag = match kind.as_str() {
        "reply" | "replyAll" => Flag::Answered,
        "forward" => Flag::Forwarded,
        _ => return Ok((Vec::new(), false)),
    };
    let source_id = source_email_id.filter(|value| !value.is_empty());
    let mailbox_source_id: Option<String> = tx
        .query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [account_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(mailbox_source_id) = mailbox_source_id else {
        return Ok((Vec::new(), false));
    };
    let mut target_header: Option<String> = if let Some(ref id) = source_id {
        tx.query_row(
            "SELECT message_id_header FROM messages WHERE id = ?1 AND account_id = ?2",
            params![id, account_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
        .filter(|value| !value.is_empty())
    } else {
        None
    };
    if target_header.is_none() && flag == Flag::Answered {
        target_header = in_reply_to
            .as_deref()
            .map(|value| value.trim().trim_start_matches('<').trim_end_matches('>'))
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
    }
    if source_id.is_none() && target_header.is_none() {
        return Ok((Vec::new(), false));
    }

    let targets: Vec<(String, bool, bool)> = {
        let mut stmt = tx.prepare(
            "SELECT m.id,
                    CASE WHEN ?5 = 'answered' THEN m.is_replied ELSE m.is_forwarded END,
                    (m.remote_state = 'present'
                     AND f.origin = 'remote'
                     AND f.selectable = 1
                     AND m.sync_link_state = 'linked'
                     AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id))
             FROM messages m
             JOIN folders f ON f.id = m.folder_id
               AND f.account_id = m.account_id
               AND f.mailbox_source_id = m.mailbox_source_id
             WHERE m.account_id = ?1 AND m.hidden = 0
               AND ((?3 IS NOT NULL AND m.id = ?3)
                    OR (?4 IS NOT NULL AND m.mailbox_source_id = ?2 AND m.message_id_header = ?4))
             ORDER BY (?3 IS NOT NULL AND m.id = ?3) DESC, m.id ASC",
        )?;
        stmt.query_map(
            params![
                account_id,
                mailbox_source_id,
                source_id.as_deref(),
                target_header.as_deref(),
                flag.name(),
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?
        .collect::<Result<Vec<_>, _>>()?
    };
    if targets.is_empty() {
        return Ok((Vec::new(), false));
    }

    let supports_writeback = match Storage::account_backend_in(tx, account_id) {
        Ok(profile) => profile.capabilities.supports_flag_writeback,
        Err(error) if error.code == ErrorCode::NotFound => false,
        Err(error) => return Err(error),
    };
    let overlapping = supports_writeback
        && super::folders::account_uses_overlapping_label_folders(tx, account_id)?;

    let update_sql = match flag {
        Flag::Answered => "UPDATE messages SET is_replied = 1, updated_at = ?2 WHERE id = ?1",
        Flag::Forwarded => "UPDATE messages SET is_forwarded = 1, updated_at = ?2 WHERE id = ?1",
        Flag::Seen | Flag::Flagged => unreachable!(),
    };
    let mut update_stmt = tx.prepare_cached(update_sql)?;
    let mut queue_stmt = tx.prepare_cached(
        "INSERT INTO flag_changes (message_id, flag, wanted, state, attempts, created_at, updated_at)
         VALUES (?1, ?2, 1, 'pending', 0, ?3, ?3)
         ON CONFLICT (message_id, flag) DO UPDATE SET
            wanted = 1,
            state = CASE WHEN flag_changes.state = 'local' THEN 'local' ELSE 'pending' END,
            attempts = 0,
            updated_at = excluded.updated_at",
    )?;

    let mut marked_ids = Vec::new();
    let mut queued_any = false;
    let mut queued_one = false;
    for (id, already_set, eligible) in targets {
        if !already_set {
            update_stmt.execute(params![&id, timestamp])?;
            marked_ids.push(id.clone());
        }
        if supports_writeback && eligible && (!overlapping || !queued_one) {
            queue_stmt.execute(params![&id, flag.name(), timestamp])?;
            let state: String = tx.query_row(
                "SELECT state FROM flag_changes WHERE message_id = ?1 AND flag = ?2",
                params![&id, flag.name()],
                |row| row.get(0),
            )?;
            if state == "pending" {
                queued_any = true;
            }
            queued_one = true;
        }
    }
    Ok((marked_ids, queued_any))
}

impl Storage {
    /// Sets a flag on a visible message and records the wish to write it back.
    /// A change that turns the flag back to what the server last confirmed
    /// cancels the earlier one instead of queueing a pointless round trip.
    #[cfg(test)]
    pub(crate) fn set_message_flag(
        &mut self,
        message_id: &str,
        flag: Flag,
        wanted: bool,
    ) -> Result<LocalChange, AppError> {
        let backends = self.account_backend_map()?;
        let tx = self.db.transaction()?;
        // A message the user can no longer see (deleted, or from a replaced
        // server generation) is refused rather than silently edited.
        let Some((
            account_id,
            cur_read,
            cur_flagged,
            cur_replied,
            cur_forwarded,
            folder_can_flag,
            folder_origin,
            sync_link_state,
            effective_folder_id,
        )) = lookup_flag_target(&tx, message_id)?
        else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let current = match flag {
            Flag::Seen => cur_read,
            Flag::Flagged => cur_flagged,
            Flag::Answered => cur_replied,
            Flag::Forwarded => cur_forwarded,
        };
        if current == wanted {
            return Ok(LocalChange::Unchanged);
        }
        let folder_origin = crate::mail::FolderOrigin::from_db_str(&folder_origin)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        let sync_link = crate::mail::SyncLinkState::from_db_str(&sync_link_state)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        let capabilities = backends
            .get(&account_id)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?
            .capabilities;
        let supports_writeback = folder_origin == crate::mail::FolderOrigin::Remote
            && sync_link == crate::mail::SyncLinkState::Linked
            && capabilities.supports_flag_writeback;
        // A folder owns its unread count when it is local, or when its backend
        // never writes flags back to a server; such a count has no STATUS
        // observation to wait for.
        let owns_count = folder_origin == crate::mail::FolderOrigin::Local
            || !capabilities.supports_flag_writeback;
        let timestamp = now();
        let outcome = apply_flag_in_tx(
            &tx,
            &account_id,
            message_id,
            flag,
            current,
            wanted,
            &effective_folder_id,
            folder_can_flag,
            supports_writeback,
            owns_count,
            &timestamp,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// Applies read / starred changes across a batch of messages in a single
    /// transaction. Each item and field reports its own result; missing or
    /// invalid items do not roll back healthy ones.
    pub(crate) fn set_messages_flags(
        &mut self,
        message_ids: &[String],
        is_read: Option<bool>,
        is_starred: Option<bool>,
    ) -> Result<BatchFlagOutcome, AppError> {
        let backends = self.account_backend_map()?;
        let tx = self.db.transaction()?;
        let timestamp = now();
        let mut results = Vec::with_capacity(message_ids.len());
        let mut affected = ArchiveEffects::default();
        let mut wake = BTreeSet::new();
        let mut seen_accounts: HashSet<String> = HashSet::new();
        let mut seen_emails: HashSet<String> = HashSet::new();

        for id in message_ids {
            if let Err(error) = crate::accounts::validate_email_id(id) {
                results.push(BatchFlagItemResult {
                    email_id: id.clone(),
                    is_read: is_read.map(|_| Err(error.clone())),
                    is_starred: is_starred.map(|_| Err(error)),
                });
                continue;
            }
            if id.starts_with(crate::mail::LOCAL_SENT_PREFIX) {
                results.push(BatchFlagItemResult {
                    email_id: id.clone(),
                    is_read: is_read.map(|_| Err(AppError::new(ErrorCode::NotFound))),
                    is_starred: is_starred.map(|_| Err(AppError::new(ErrorCode::NotFound))),
                });
                continue;
            }
            let Some((
                account_id,
                cur_read,
                cur_flagged,
                _cur_replied,
                _cur_forwarded,
                folder_can_flag,
                folder_origin,
                sync_link_state,
                effective_folder_id,
            )) = lookup_flag_target(&tx, id)?
            else {
                results.push(BatchFlagItemResult {
                    email_id: id.clone(),
                    is_read: is_read.map(|_| Err(AppError::new(ErrorCode::NotFound))),
                    is_starred: is_starred.map(|_| Err(AppError::new(ErrorCode::NotFound))),
                });
                continue;
            };
            let resolved = (|| -> Result<(bool, bool), AppError> {
                let folder_origin = crate::mail::FolderOrigin::from_db_str(&folder_origin)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                let sync_link = crate::mail::SyncLinkState::from_db_str(&sync_link_state)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                let capabilities = backends
                    .get(&account_id)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?
                    .capabilities;
                let supports_writeback = folder_origin == crate::mail::FolderOrigin::Remote
                    && sync_link == crate::mail::SyncLinkState::Linked
                    && capabilities.supports_flag_writeback;
                let owns_count = folder_origin == crate::mail::FolderOrigin::Local
                    || !capabilities.supports_flag_writeback;
                Ok((supports_writeback, owns_count))
            })();
            let mut item_result = BatchFlagItemResult {
                email_id: id.clone(),
                is_read: None,
                is_starred: None,
            };
            let mut changed = false;
            for (wanted, flag, current, output) in [
                (is_read, Flag::Seen, cur_read, &mut item_result.is_read),
                (
                    is_starred,
                    Flag::Flagged,
                    cur_flagged,
                    &mut item_result.is_starred,
                ),
            ] {
                let Some(wanted) = wanted else {
                    continue;
                };
                let outcome = match &resolved {
                    Ok((supports_writeback, owns_count)) => apply_flag_in_tx(
                        &tx,
                        &account_id,
                        id,
                        flag,
                        current,
                        wanted,
                        &effective_folder_id,
                        folder_can_flag,
                        *supports_writeback,
                        *owns_count,
                        &timestamp,
                    ),
                    Err(error) => Err(error.clone()),
                };
                if let Ok(change) = outcome {
                    if change == LocalChange::Queued {
                        wake.insert(account_id.clone());
                    }
                    if change != LocalChange::Unchanged {
                        changed = true;
                    }
                }
                *output = Some(outcome);
            }
            if changed {
                if seen_accounts.insert(account_id.clone()) {
                    affected.account_ids.push(account_id);
                }
                if seen_emails.insert(id.clone()) {
                    affected.email_ids.push(id.clone());
                    affected.changed_count += 1;
                }
            }
            results.push(item_result);
        }

        tx.commit()?;
        Ok(BatchFlagOutcome {
            results,
            affected,
            wake,
        })
    }

    /// Marks every cached visible unread message matching `scope` as read in
    /// one transaction (without the 500-item selection cap), queueing server
    /// `\Seen` write-back for remote linked messages and updating folder unread
    /// counts immediately.
    pub(crate) fn mark_scope_read(
        &mut self,
        scope: &MarkReadScope,
        account_ids: Option<&[String]>,
    ) -> Result<(u32, ArchiveEffects, BTreeSet<String>), AppError> {
        let backends = self.account_backend_map()?;
        let tx = self.db.transaction()?;
        let timestamp = now();

        let account_ids = account_ids.map(|ids| super::encode(&ids)).transpose()?;
        let target_ids: Vec<String> = match scope {
            MarkReadScope::Folder { folder_id } => {
                let root: Option<(String, String, String)> = tx
                    .prepare_cached(
                        "SELECT f.account_id, f.mailbox_source_id, f.role
                         FROM folders f
                         JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                         WHERE f.id = ?1",
                    )?
                    .query_row([folder_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .optional()?;
                let Some((account_id, source_id, root_role)) = root else {
                    return Err(AppError::new(ErrorCode::NotFound));
                };
                if root_role == "drafts" || root_role == "sent" {
                    return Err(AppError::new(ErrorCode::Validation));
                }
                let child_guard = match root_role.as_str() {
                    "junk" => "c.role NOT IN ('trash', 'drafts', 'sent')",
                    "trash" => "c.role NOT IN ('junk', 'drafts', 'sent')",
                    _ => "c.role NOT IN ('junk', 'trash', 'drafts', 'sent')",
                };
                let folder_ids: Vec<String> = {
                    let virtual_summary_c = super::folders::virtual_summary_folder_sql!("c");
                    let sql = format!(
                        "WITH RECURSIVE subtree(id, role, selectable, depth) AS (
                            SELECT id, role, selectable, 0
                            FROM folders
                            WHERE id = ?1 AND account_id = ?2 AND mailbox_source_id = ?3
                            UNION ALL
                            SELECT c.id, c.role, c.selectable, s.depth + 1
                            FROM folders c
                            JOIN subtree s ON c.parent_id = s.id
                            WHERE c.account_id = ?2 AND c.mailbox_source_id = ?3
                              AND s.depth < 32 AND {child_guard}
                              AND NOT {virtual_summary_c}
                         )
                         SELECT DISTINCT s.id FROM subtree s
                         WHERE s.selectable = 1"
                    );
                    let mut stmt = tx.prepare(&sql)?;
                    stmt.query_map(params![folder_id, account_id, source_id], |r| r.get(0))?
                        .collect::<Result<Vec<_>, _>>()?
                };
                if folder_ids.is_empty() {
                    Vec::new()
                } else {
                    let presence = super::messages::QueryTablePresence::load(&tx)?;
                    let del_guard = if presence.has_deletions {
                        " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)"
                    } else {
                        ""
                    };
                    let move_guard = if presence.has_moves {
                        " AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)"
                    } else {
                        ""
                    };
                    let mut guards = String::new();
                    if presence.has_archives {
                        guards.push_str(&format!(" AND NOT {}", presence.archived_sql("m", "f")));
                    }
                    if presence.has_active_snoozes {
                        guards.push_str(&format!(" AND NOT {}", presence.snoozed_sql("m", "f")));
                    }
                    if presence.has_set_aside {
                        guards.push_str(&format!(" AND NOT {}", presence.set_aside_sql("m", "f")));
                    }
                    if presence.has_blocked_senders {
                        guards.push_str(&format!(
                            " AND (f.role IN ('junk', 'trash') OR NOT {})",
                            presence.blocked_sql("m")
                        ));
                    }
                    let encoded = super::encode(&folder_ids)?;
                    let mut ids: Vec<String> = {
                        let sql = format!(
                            "SELECT m.id
                             FROM folders f
                             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                             CROSS JOIN messages m INDEXED BY messages_unread_by_sender ON m.folder_id = f.id
                             WHERE f.id IN (SELECT value FROM json_each(?3))
                               AND f.account_id = ?1 AND f.mailbox_source_id = ?2 AND f.selectable = 1
                               AND m.account_id = ?1 AND m.mailbox_source_id = ?2
                               AND m.remote_state = 'present' AND m.hidden = 0 AND m.is_read = 0
                               AND (?4 IS NULL OR m.account_id IN (SELECT value FROM json_each(?4)))
                               {del_guard}{move_guard}{guards}"
                        );
                        let mut stmt = tx.prepare_cached(&sql)?;
                        stmt.query_map(params![account_id, source_id, encoded, account_ids], |r| {
                            r.get(0)
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                    };
                    if presence.has_moves {
                        let moving_sql = format!(
                            "SELECT m.id
                             FROM message_moves mv INDEXED BY message_moves_target
                             CROSS JOIN messages m ON m.id = mv.message_id
                             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                             JOIN folders f ON f.id = mv.target_folder_id
                                  AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                             WHERE mv.target_folder_id IN (SELECT value FROM json_each(?3))
                               AND m.account_id = ?1 AND m.mailbox_source_id = ?2
                               AND m.remote_state = 'present' AND m.hidden = 0 AND m.is_read = 0 AND f.selectable = 1
                               AND (?4 IS NULL OR m.account_id IN (SELECT value FROM json_each(?4)))
                               {del_guard}{guards}"
                        );
                        let mut mstmt = tx.prepare_cached(&moving_sql)?;
                        ids.extend(
                            mstmt
                                .query_map(
                                    params![account_id, source_id, encoded, account_ids],
                                    |r| r.get(0),
                                )?
                                .collect::<Result<Vec<String>, _>>()?,
                        );
                    }
                    ids
                }
            }
            MarkReadScope::Account { account_id } => {
                let source_id: Option<String> = tx
                    .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
                    .query_row([account_id], |r| r.get(0))
                    .optional()?;
                let Some(source_id) = source_id else {
                    return Err(AppError::new(ErrorCode::NotFound));
                };
                let virtual_summary_f = super::folders::virtual_summary_folder_sql!("f");
                let sql = format!(
                    "SELECT m.id
                     FROM messages m
                     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                     JOIN folders f ON f.id = COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
                          AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                     WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                       AND m.remote_state = 'present' AND m.hidden = 0 AND m.is_read = 0 AND f.selectable = 1
                       AND f.role NOT IN ('junk', 'trash', 'drafts', 'sent')
                       AND NOT {virtual_summary_f}
                       AND (?3 IS NULL OR m.account_id IN (SELECT value FROM json_each(?3)))
                       AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                       AND NOT {}
                       AND NOT {}
                       AND NOT {}",
                    snoozed_sql!(),
                    set_aside_sql!(),
                    blocked_sql!()
                );
                let mut stmt = tx.prepare(&sql)?;
                stmt.query_map(params![account_id, source_id, account_ids], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?
            }
            MarkReadScope::Archived { account_id } => {
                let mut sql = format!(
                    "SELECT m.id
                     FROM messages m
                     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                     JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                          AND f.mailbox_source_id = m.mailbox_source_id
                     WHERE m.remote_state = 'present' AND m.hidden = 0 AND m.is_read = 0
                       AND f.selectable = 1 AND f.role = 'inbox' AND f.origin = 'remote'
                       AND (?1 IS NULL OR m.account_id IN (SELECT value FROM json_each(?1)))
                       AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                       AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                       AND {}
                       AND NOT {}",
                    archived_sql!(),
                    blocked_sql!()
                );
                let mut values: Vec<Value> = vec![account_ids.clone().into()];
                if let Some(aid) = account_id {
                    let exists: bool = tx
                        .prepare_cached("SELECT EXISTS (SELECT 1 FROM accounts WHERE id = ?1)")?
                        .query_row([aid], |r| r.get(0))?;
                    if !exists {
                        return Err(AppError::new(ErrorCode::NotFound));
                    }
                    sql.push_str(" AND m.account_id = ?2");
                    values.push(aid.clone().into());
                }
                let mut stmt = tx.prepare(&sql)?;
                stmt.query_map(params_from_iter(values), |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?
            }
            MarkReadScope::SetAside { account_id } => {
                let mut sql = format!(
                    "SELECT m.id
                     FROM messages m
                     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                     JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                          AND f.mailbox_source_id = m.mailbox_source_id
                     WHERE m.remote_state = 'present' AND m.is_read = 0
                       AND f.selectable = 1 AND f.role = 'inbox' AND f.origin = 'remote'
                       AND (?1 IS NULL OR m.account_id IN (SELECT value FROM json_each(?1)))
                       AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                       AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                       AND {}
                       AND NOT {}",
                    set_aside_sql!(),
                    blocked_sql!()
                );
                let mut values: Vec<Value> = vec![account_ids.clone().into()];
                if let Some(aid) = account_id {
                    let exists: bool = tx
                        .prepare_cached("SELECT EXISTS (SELECT 1 FROM accounts WHERE id = ?1)")?
                        .query_row([aid], |r| r.get(0))?;
                    if !exists {
                        return Err(AppError::new(ErrorCode::NotFound));
                    }
                    sql.push_str(" AND m.account_id = ?2");
                    values.push(aid.clone().into());
                }
                let mut stmt = tx.prepare(&sql)?;
                stmt.query_map(params_from_iter(values), |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?
            }
            MarkReadScope::UnifiedRole { role } => {
                if !matches!(
                    role,
                    FolderRole::Inbox | FolderRole::Archive | FolderRole::Junk | FolderRole::Trash
                ) {
                    return Err(AppError::new(ErrorCode::Validation));
                }
                let role_guards = match role {
                    FolderRole::Inbox => format!(
                        " AND NOT {} AND NOT {} AND NOT {} AND NOT {}",
                        archived_sql!(),
                        snoozed_sql!(),
                        set_aside_sql!(),
                        blocked_sql!()
                    ),
                    FolderRole::Archive => format!(" AND NOT {}", blocked_sql!()),
                    _ => String::new(),
                };
                let sql = format!(
                    "SELECT m.id
                     FROM messages m
                     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                     JOIN folders f ON f.id = COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
                          AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                     WHERE m.remote_state = 'present' AND m.hidden = 0 AND m.is_read = 0
                       AND f.selectable = 1 AND f.origin = 'remote' AND f.role = ?1
                       AND (?2 IS NULL OR m.account_id IN (SELECT value FROM json_each(?2)))
                       AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id){role_guards}"
                );
                let mut stmt = tx.prepare(&sql)?;
                stmt.query_map(params![role.as_db_str(), account_ids], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?
            }
            MarkReadScope::InboxCategory {
                category,
                account_id,
                focused_only,
            } => {
                let presence = super::messages::QueryTablePresence::load(&tx)?;
                let mut values: Vec<Value> = vec![
                    category.as_db_str().to_owned().into(),
                    account_ids.clone().into(),
                ];
                let mut extra = String::new();
                if let Some(aid) = account_id {
                    let exists: bool = tx
                        .prepare_cached("SELECT EXISTS (SELECT 1 FROM accounts WHERE id = ?1)")?
                        .query_row([aid], |r| r.get(0))?;
                    if !exists {
                        return Err(AppError::new(ErrorCode::NotFound));
                    }
                    extra.push_str(" AND m.account_id = ?");
                    values.push(aid.clone().into());
                }
                if *focused_only {
                    extra.push_str(&format!(
                        " AND NOT {}",
                        presence.cat.in_main_list_sql("m", "f")
                    ));
                    values.push(verification_code_cutoff().into());
                }
                let cat_expr = presence.cat.effective_category_sql("m");
                let del_guard = if presence.has_deletions {
                    " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)"
                } else {
                    ""
                };
                let move_guard = if presence.has_moves {
                    " AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)"
                } else {
                    ""
                };
                let mut guards = String::new();
                if presence.has_archives {
                    guards.push_str(&format!(" AND NOT {}", presence.archived_sql("m", "f")));
                }
                if presence.has_active_snoozes {
                    guards.push_str(&format!(" AND NOT {}", presence.snoozed_sql("m", "f")));
                }
                if presence.has_set_aside {
                    guards.push_str(&format!(" AND NOT {}", presence.set_aside_sql("m", "f")));
                }
                if presence.has_blocked_senders {
                    guards.push_str(&format!(" AND NOT {}", presence.blocked_sql("m")));
                }
                let sql = format!(
                    "SELECT m.id
                     FROM folders f
                     JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                     CROSS JOIN messages m INDEXED BY messages_unread_by_sender ON m.folder_id = f.id
                     WHERE f.selectable = 1 AND f.origin = 'remote' AND f.role = 'inbox'
                       AND m.account_id = f.account_id AND m.mailbox_source_id = f.mailbox_source_id
                       AND m.remote_state = 'present' AND m.hidden = 0 AND m.is_read = 0
                       {del_guard}{move_guard}{guards}
                       AND {cat_expr} = ?1
                       AND (?2 IS NULL OR m.account_id IN (SELECT value FROM json_each(?2))){extra}"
                );
                let mut ids: Vec<String> = tx
                    .prepare_cached(&sql)?
                    .query_map(params_from_iter(values.iter().cloned()), |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                if presence.has_moves {
                    let moving_sql = format!(
                        "SELECT m.id
                         FROM message_moves mv INDEXED BY message_moves_target
                         CROSS JOIN messages m ON m.id = mv.message_id
                         JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                         JOIN folders f ON f.id = mv.target_folder_id
                              AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                         WHERE f.selectable = 1 AND f.origin = 'remote' AND f.role = 'inbox'
                           AND m.remote_state = 'present' AND m.is_read = 0
                           {del_guard}{guards}
                           AND {cat_expr} = ?1
                           AND (?2 IS NULL OR m.account_id IN (SELECT value FROM json_each(?2))){extra}"
                    );
                    ids.extend(
                        tx.prepare_cached(&moving_sql)?
                            .query_map(params_from_iter(values), |r| r.get(0))?
                            .collect::<Result<Vec<String>, _>>()?,
                    );
                }
                ids
            }
            MarkReadScope::Tag { tag_id } => {
                let tag_id = super::tags::parse_canonical_uuid(tag_id, "tagId")?;
                let exists: bool = tx
                    .prepare_cached("SELECT EXISTS (SELECT 1 FROM mail_tags WHERE id = ?1)")?
                    .query_row([&tag_id], |r| r.get(0))?;
                if !exists {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                let mirror_f = super::folders::virtual_mirror_folder_sql!("f");
                let blocked = blocked_sql!();
                let sql = format!(
                    "SELECT m.id
                     FROM message_tags mt INDEXED BY message_tags_by_tag
                     CROSS JOIN messages m INDEXED BY messages_by_message_id
                       ON m.account_id = mt.account_id AND m.message_id_header = substr(mt.archive_key, 3)
                     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                     JOIN folders f ON f.id = COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
                          AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                     WHERE mt.tag_id = ?1
                       AND mt.archive_key GLOB 'm:*' AND mt.archive_key <> 'm:'
                       AND m.mailbox_source_id = mt.mailbox_source_id
                       AND m.remote_state = 'present' AND m.hidden = 0 AND m.is_read = 0
                       AND f.selectable = 1 AND f.role NOT IN ('junk', 'trash')
                       AND NOT {mirror_f}
                       AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                       AND NOT {blocked}
                       AND (?2 IS NULL OR m.account_id IN (SELECT value FROM json_each(?2)))
                     UNION
                     SELECT m.id
                     FROM message_tags mt INDEXED BY message_tags_by_tag
                     CROSS JOIN messages m ON m.id = substr(mt.archive_key, 3)
                     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                     JOIN folders f ON f.id = COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
                          AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                     WHERE mt.tag_id = ?1
                       AND mt.archive_key GLOB 'i:*'
                       AND COALESCE(m.message_id_header, '') = ''
                       AND m.account_id = mt.account_id AND m.mailbox_source_id = mt.mailbox_source_id
                       AND m.remote_state = 'present' AND m.is_read = 0
                       AND f.selectable = 1 AND f.role NOT IN ('junk', 'trash')
                       AND NOT {mirror_f}
                       AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                       AND NOT {blocked}
                       AND (?2 IS NULL OR m.account_id IN (SELECT value FROM json_each(?2)))"
                );
                let mut stmt = tx.prepare_cached(&sql)?;
                stmt.query_map(params![tag_id, account_ids], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?
            }
        };

        let mut affected = ArchiveEffects::default();
        let mut wake = BTreeSet::new();
        let mut seen_accounts: HashSet<String> = HashSet::new();
        let mut changed_ids: Vec<String> = Vec::new();

        for id in target_ids {
            let Some((account_id, change)) =
                mark_unread_message_in_tx(&tx, &backends, &id, &timestamp)?
            else {
                continue;
            };
            if change == LocalChange::Queued {
                wake.insert(account_id.clone());
            }
            if change != LocalChange::Unchanged {
                if seen_accounts.insert(account_id.clone()) {
                    affected.account_ids.push(account_id);
                }
                if affected.email_ids.len() < 500 {
                    affected.email_ids.push(id.clone());
                }
                affected.changed_count = affected.changed_count.saturating_add(1);
                changed_ids.push(id);
            }
        }

        if !changed_ids.is_empty() {
            let has_pending_snooze: bool = tx
                .prepare_cached(
                    "SELECT EXISTS (SELECT 1 FROM message_snoozes WHERE snoozed_until IS NULL AND awakened_at IS NOT NULL AND reminder_dismissed = 0)",
                )?
                .query_row([], |r| r.get(0))?;
            if has_pending_snooze {
                let encoded = super::encode(&changed_ids)?;
                tx.prepare_cached(
                    "UPDATE message_snoozes
                     SET reminder_dismissed = 1
                     WHERE snoozed_until IS NULL AND awakened_at IS NOT NULL AND reminder_dismissed = 0
                       AND (account_id, mailbox_source_id, archive_key) IN (
                         SELECT m.account_id, m.mailbox_source_id,
                                CASE WHEN COALESCE(m.message_id_header, '') <> '' THEN 'm:' || m.message_id_header
                                     ELSE 'i:' || m.id END
                         FROM messages m
                         JOIN folders f ON f.id = COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
                              AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                         WHERE f.role = 'inbox' AND m.hidden = 0
                           AND m.id IN (SELECT value FROM json_each(?1))
                       )",
                )?
                .execute([encoded])?;
            }
        }

        tx.commit()?;
        Ok((affected.changed_count, affected, wake))
    }

    /// Changes still waiting for the server, oldest first, for one account.
    /// Exhausted rows (`attempts >= MAX_ATTEMPTS`) are skipped in SQL so they
    /// never starve newer pending changes behind `LIMIT`.
    pub(crate) fn pending_changes(
        &self,
        account_id: &str,
        limit: usize,
    ) -> Result<Vec<PendingChange>, AppError> {
        let mut statement = self.db.prepare(
            "SELECT m.id, m.account_id, m.mailbox_source_id, m.folder_id, f.remote_name,
                    m.uid_validity, m.uid, c.flag, c.wanted, c.attempts, f.can_flag
             FROM flag_changes c
             JOIN messages m ON m.id = c.message_id
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                  AND f.mailbox_source_id = m.mailbox_source_id
             JOIN folder_sync_cursors s ON s.folder_id = m.folder_id AND s.uid_validity = m.uid_validity
             WHERE m.account_id = ?1 AND c.state = 'pending' AND c.attempts < ?2 AND m.remote_state = 'present' AND m.hidden = 0
               -- A message on its way to another folder gets its flags at
               -- the new place once the move lands.
               AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
             ORDER BY c.updated_at, c.message_id
             LIMIT ?3",
        )?;
        let rows = statement
            .query_map(params![account_id, MAX_ATTEMPTS, limit as i64], |row| {
                let flag: String = row.get(7)?;
                Ok((
                    PendingChange {
                        message_id: row.get(0)?,
                        account_id: row.get(1)?,
                        mailbox_source_id: row.get(2)?,
                        folder_id: row.get(3)?,
                        remote_name: row.get(4)?,
                        uid_validity: row.get(5)?,
                        uid: row.get(6)?,
                        flag: Flag::Seen,
                        wanted: row.get(8)?,
                        attempts: row.get(9)?,
                        folder_can_flag: row.get(10)?,
                    },
                    flag,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(change, flag)| {
                Flag::parse(&flag)
                    .map(|flag| PendingChange { flag, ..change })
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))
            })
            .collect()
    }

    /// The server confirmed the change. It is only removed while it still says
    /// what was sent: a newer toggle made meanwhile stays queued.
    pub(crate) fn finish_change(
        &mut self,
        message_id: &str,
        flag: Flag,
        sent: bool,
    ) -> Result<bool, AppError> {
        let removed = self.db.execute(
            "DELETE FROM flag_changes WHERE message_id = ?1 AND flag = ?2 AND wanted = ?3 AND state = 'pending'",
            params![message_id, flag.name(), sent],
        )?;
        Ok(removed > 0)
    }

    /// Confirms a batch of server-applied flag changes in a single transaction.
    pub(crate) fn finish_changes(&mut self, changes: &[PendingChange]) -> Result<usize, AppError> {
        if changes.is_empty() {
            return Ok(0);
        }
        let tx = self.db.transaction()?;
        let mut removed = 0usize;
        {
            let mut stmt = tx.prepare_cached(
                "DELETE FROM flag_changes
                 WHERE message_id = ?1 AND flag = ?2 AND wanted = ?3 AND state = 'pending'",
            )?;
            for change in changes {
                removed += stmt.execute(params![
                    change.message_id,
                    change.flag.name(),
                    change.wanted
                ])?;
            }
        }
        tx.commit()?;
        Ok(removed)
    }

    /// A transient failure: keep the change and count the attempt.
    pub(crate) fn retry_change(&mut self, message_id: &str, flag: Flag) -> Result<(), AppError> {
        self.db.execute(
            "UPDATE flag_changes SET attempts = attempts + 1, updated_at = ?3
             WHERE message_id = ?1 AND flag = ?2 AND state = 'pending'",
            params![message_id, flag.name(), now()],
        )?;
        Ok(())
    }

    /// Records a transient failure for a batch of changes in a single transaction.
    pub(crate) fn retry_changes(&mut self, changes: &[PendingChange]) -> Result<(), AppError> {
        if changes.is_empty() {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        let timestamp = now();
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE flag_changes SET attempts = attempts + 1, updated_at = ?3
                 WHERE message_id = ?1 AND flag = ?2 AND state = 'pending'",
            )?;
            for change in changes {
                stmt.execute(params![change.message_id, change.flag.name(), timestamp])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The server cannot store this flag in this folder: remember that for the
    /// folder and keep every starred change there on this device only. Returns
    /// how many changes moved from waiting to local-only.
    pub(crate) fn mark_folder_unflaggable(&mut self, folder_id: &str) -> Result<usize, AppError> {
        let tx = self.db.transaction()?;
        tx.execute("UPDATE folders SET can_flag = 0 WHERE id = ?1", [folder_id])?;
        let moved = tx.execute(
            "UPDATE flag_changes SET state = 'local', updated_at = ?2
             WHERE flag = 'flagged' AND state = 'pending'
               AND message_id IN (SELECT id FROM messages WHERE folder_id = ?1)",
            params![folder_id, now()],
        )?;
        tx.commit()?;
        Ok(moved)
    }

    pub(crate) fn mark_folder_flaggable(&mut self, folder_id: &str) -> Result<(), AppError> {
        self.db.execute(
            "UPDATE folders SET can_flag = 1 WHERE id = ?1 AND can_flag IS NOT 1",
            [folder_id],
        )?;
        Ok(())
    }

    /// Transitions specific pending flag changes to `local` (kept on this
    /// device only) without altering folder-wide star support.
    pub(crate) fn mark_changes_local(
        &mut self,
        changes: &[PendingChange],
    ) -> Result<usize, AppError> {
        if changes.is_empty() {
            return Ok(0);
        }
        let tx = self.db.transaction()?;
        let timestamp = now();
        let mut moved = 0usize;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE flag_changes SET state = 'local', updated_at = ?3
                 WHERE message_id = ?1 AND flag = ?2 AND state = 'pending'",
            )?;
            for change in changes {
                moved += stmt.execute(params![change.message_id, change.flag.name(), timestamp])?;
            }
        }
        tx.commit()?;
        Ok(moved)
    }
}
