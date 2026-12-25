//! Local-only "Set aside" reference parking for inbox messages.
//!
//! Mirroring `message_archives` and `message_snoozes`, setting a message aside
//! never talks to the server: the message stays in INBOX remotely and MailX
//! parks it locally in a timeless reference list until the user archives,
//! snoozes, deletes, moves, or returns it to Inbox.
//!
//! Rows are keyed by `(account_id, mailbox_source_id, archive_key)` (`'m:'` +
//! `Message-ID` header, falling back to `'i:'` + local id) so set-aside state
//! survives IMAP `UIDVALIDITY` resets.

use std::collections::{BTreeSet, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};

use super::Storage;
use super::archives::{ArchiveEffects, ArchiveKey, MAX_ARCHIVE_BATCH};
use super::snoozes::StoredSnooze;
use crate::error::{AppError, ErrorCode};
use crate::mail::{EmailSummary, SelectedEmail};

#[derive(Clone, Debug)]
pub(crate) struct SetAsideEntry {
    pub(crate) key: ArchiveKey,
    before: Option<String>,
    after: Option<String>,
    removed_archive_at: Option<String>,
    removed_snooze: Option<StoredSnooze>,
}

#[derive(Clone, Debug)]
pub(crate) struct SetAsideChange {
    pub(crate) processed_count: u32,
    pub(crate) skipped_ids: Vec<String>,
    pub(crate) touched_keys: BTreeSet<ArchiveKey>,
    pub(crate) entries: Vec<SetAsideEntry>,
    pub(crate) effects: ArchiveEffects,
}

fn inbox_key(
    tx: &Transaction<'_>,
    message_id: &str,
) -> Result<Option<(String, String, String)>, AppError> {
    let mut stmt = tx.prepare_cached(
        "SELECT m.account_id, m.mailbox_source_id,
                CASE WHEN COALESCE(m.message_id_header, '') <> ''
                     THEN 'm:' || m.message_id_header ELSE 'i:' || m.id END
         FROM messages m
         JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
              AND f.mailbox_source_id = m.mailbox_source_id
         WHERE m.id = ?1 AND m.remote_state = 'present' AND f.selectable = 1
           AND f.role = 'inbox'
           AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
           AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)",
    )?;
    stmt.query_row([message_id], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })
    .optional()
    .map_err(AppError::from)
}

pub(super) fn stored(tx: &Transaction<'_>, key: &ArchiveKey) -> Result<Option<String>, AppError> {
    let mut stmt = tx.prepare_cached(
        "SELECT set_aside_at FROM message_set_aside
         WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
    )?;
    Ok(stmt
        .query_row(params![key.account_id, key.source_id, key.key], |r| {
            r.get(0)
        })
        .optional()?)
}

fn stored_archive(tx: &Transaction<'_>, key: &ArchiveKey) -> Result<Option<String>, AppError> {
    let mut stmt = tx.prepare_cached(
        "SELECT archived_at FROM message_archives
         WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
    )?;
    Ok(stmt
        .query_row(params![key.account_id, key.source_id, key.key], |r| {
            r.get(0)
        })
        .optional()?)
}

pub(super) fn write_state(
    tx: &Transaction<'_>,
    key: &ArchiveKey,
    value: Option<&str>,
) -> Result<(), AppError> {
    if let Some(value) = value {
        tx.prepare_cached(
            "INSERT INTO message_set_aside (account_id, mailbox_source_id, archive_key, set_aside_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(account_id, mailbox_source_id, archive_key) DO UPDATE SET
                set_aside_at = excluded.set_aside_at",
        )?
        .execute(params![key.account_id, key.source_id, key.key, value])?;
    } else {
        tx.prepare_cached(
            "DELETE FROM message_set_aside
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
        )?
        .execute(params![key.account_id, key.source_id, key.key])?;
    }
    Ok(())
}

pub(super) fn delete_for_key(tx: &Transaction<'_>, key: &ArchiveKey) -> Result<(), AppError> {
    tx.prepare_cached(
        "DELETE FROM message_set_aside
         WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
    )?
    .execute(params![key.account_id, key.source_id, key.key])?;
    Ok(())
}

pub(super) fn clear_for_message(tx: &Transaction<'_>, message_id: &str) -> Result<(), AppError> {
    tx.prepare_cached(
        "DELETE FROM message_set_aside WHERE (account_id, mailbox_source_id, archive_key) IN (
           SELECT m.account_id, m.mailbox_source_id,
                  CASE WHEN COALESCE(m.message_id_header, '') <> '' THEN 'm:' || m.message_id_header
                       ELSE 'i:' || m.id END
           FROM messages m WHERE m.id = ?1)",
    )?
    .execute([message_id])?;
    Ok(())
}

/// Removes a message's set-aside row once no remaining present inbox copy in
/// the same account and mailbox source still shares its archive key.
pub(super) fn clear_orphaned_for_message(
    tx: &Transaction<'_>,
    message_id: &str,
) -> Result<(), AppError> {
    let key: Option<(String, String, Option<String>)> = tx
        .prepare_cached(
            "SELECT account_id, mailbox_source_id, message_id_header FROM messages WHERE id = ?1",
        )?
        .query_row([message_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    let Some((account_id, source_id, header)) = key else {
        return Ok(());
    };
    let header_non_empty = header.as_deref().filter(|h| !h.is_empty());
    let archive_key = match header_non_empty {
        Some(h) => format!("m:{h}"),
        None => format!("i:{message_id}"),
    };
    let still_in_inbox: bool = if let Some(h) = header_non_empty {
        tx.prepare_cached(
            "SELECT EXISTS (
                SELECT 1 FROM messages m
                JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                     AND f.mailbox_source_id = m.mailbox_source_id
                WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                  AND m.message_id_header = ?3
                  AND m.remote_state = 'present' AND f.selectable = 1 AND f.role = 'inbox'
                  AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                  AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
             )",
        )?
        .query_row(params![account_id, source_id, h], |r| r.get(0))?
    } else {
        tx.prepare_cached(
            "SELECT EXISTS (
                SELECT 1 FROM messages m
                JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                     AND f.mailbox_source_id = m.mailbox_source_id
                WHERE m.id = ?1 AND m.account_id = ?2 AND m.mailbox_source_id = ?3
                  AND COALESCE(m.message_id_header, '') = ''
                  AND m.remote_state = 'present' AND f.selectable = 1 AND f.role = 'inbox'
                  AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                  AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
             )",
        )?
        .query_row(params![message_id, account_id, source_id], |r| r.get(0))?
    };
    if !still_in_inbox {
        tx.prepare_cached(
            "DELETE FROM message_set_aside
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
        )?
        .execute(params![account_id, source_id, archive_key])?;
    }
    Ok(())
}

impl Storage {
    pub(crate) fn has_any_set_aside(&self) -> Result<bool, AppError> {
        Ok(self
            .db
            .prepare_cached("SELECT EXISTS (SELECT 1 FROM message_set_aside)")?
            .query_row([], |r| r.get(0))?)
    }

    /// Batch lookup of which already-fetched visible inbox message ids are set aside.
    /// Zero queries when `message_set_aside` is empty.
    pub(crate) fn lookup_set_aside_for_ids(
        &self,
        ids: &[String],
    ) -> Result<HashSet<String>, AppError> {
        if ids.is_empty() || !self.has_any_set_aside()? {
            return Ok(HashSet::new());
        }
        let encoded = super::encode(&ids)?;
        let mut stmt = self.db.prepare_cached(
            "SELECT m.id
             FROM messages m
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                  AND f.mailbox_source_id = m.mailbox_source_id
             JOIN message_set_aside sa ON sa.account_id = m.account_id
                  AND sa.mailbox_source_id = m.mailbox_source_id
                  AND sa.archive_key = CASE WHEN COALESCE(m.message_id_header, '') <> ''
                                            THEN 'm:' || m.message_id_header ELSE 'i:' || m.id END
             WHERE m.id IN (SELECT value FROM json_each(?1))
               AND m.remote_state = 'present' AND f.selectable = 1 AND f.role = 'inbox'
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
               AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)",
        )?;
        let rows = stmt.query_map([encoded], |row| row.get::<_, String>(0))?;
        let mut set = HashSet::new();
        for entry in rows {
            set.insert(entry?);
        }
        Ok(set)
    }

    pub(crate) fn attach_set_aside(&self, items: &mut [EmailSummary]) -> Result<(), AppError> {
        if items.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = items
            .iter()
            .filter(|item| !item.local_only)
            .map(|item| item.id.clone())
            .collect();
        let set = self.lookup_set_aside_for_ids(&ids)?;
        if set.is_empty() {
            return Ok(());
        }
        for item in items {
            if set.contains(&item.id) {
                item.set_aside = true;
            }
        }
        Ok(())
    }

    pub(crate) fn attach_selected_set_aside(
        &self,
        items: &mut [SelectedEmail],
    ) -> Result<(), AppError> {
        if items.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = items
            .iter()
            .filter(|item| !item.local_only)
            .map(|item| item.id.clone())
            .collect();
        let set = self.lookup_set_aside_for_ids(&ids)?;
        if set.is_empty() {
            return Ok(());
        }
        for item in items {
            if set.contains(&item.id) {
                item.set_aside = true;
            }
        }
        Ok(())
    }

    /// Sets aside (`set_aside = true`) or returns to Inbox (`false`) a batch of
    /// visible inbox messages in one transaction.
    pub(crate) fn change_set_aside(
        &mut self,
        message_ids: &[String],
        set_aside: bool,
        partial: bool,
        now: &str,
    ) -> Result<SetAsideChange, AppError> {
        let mut seen: HashSet<&str> = HashSet::with_capacity(message_ids.len());
        let mut ids: Vec<&str> = Vec::with_capacity(message_ids.len());
        for id in message_ids {
            if seen.insert(id.as_str()) {
                ids.push(id);
            }
        }
        if ids.is_empty() || ids.len() > MAX_ARCHIVE_BATCH {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let tx = self.db.transaction()?;
        let mut keys = BTreeSet::new();
        let mut skipped_ids = Vec::new();
        for id in &ids {
            match inbox_key(&tx, id)? {
                Some((account_id, source_id, key)) => {
                    keys.insert(ArchiveKey {
                        account_id,
                        source_id,
                        key,
                    });
                }
                None if partial => skipped_ids.push((*id).to_owned()),
                None => return Err(AppError::new(ErrorCode::NotFound)),
            }
        }
        if keys.is_empty() {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let mut change = SetAsideChange {
            processed_count: (ids.len() - skipped_ids.len()) as u32,
            skipped_ids,
            touched_keys: keys,
            entries: Vec::new(),
            effects: ArchiveEffects::default(),
        };
        for key in &change.touched_keys {
            let before = stored(&tx, key)?;
            let removed_archive_at = if set_aside {
                stored_archive(&tx, key)?
            } else {
                None
            };
            let removed_snooze = if set_aside {
                super::snoozes::stored(&tx, key)?
            } else {
                None
            };
            if before.is_some() == set_aside
                && removed_archive_at.is_none()
                && removed_snooze.is_none()
            {
                continue;
            }
            let after = set_aside.then(|| now.to_owned());
            super::archives::collect_effects(&tx, key, &mut change.effects)?;
            write_state(&tx, key, after.as_deref())?;
            if removed_archive_at.is_some() {
                tx.prepare_cached(
                    "DELETE FROM message_archives
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
                )?
                .execute(params![key.account_id, key.source_id, key.key])?;
            }
            if removed_snooze.is_some() {
                super::snoozes::delete_for_key(&tx, key)?;
            }
            change.entries.push(SetAsideEntry {
                key: key.clone(),
                before,
                after,
                removed_archive_at,
                removed_snooze,
            });
        }
        tx.commit()?;
        Ok(change)
    }

    /// Restores the exact set-aside, archive, and snooze states changed by a prior receipt.
    pub(crate) fn restore_set_aside(
        &mut self,
        entries: &[SetAsideEntry],
    ) -> Result<ArchiveEffects, AppError> {
        let tx = self.db.transaction()?;
        let mut effects = ArchiveEffects::default();
        for entry in entries {
            let current_source: Option<String> = tx
                .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
                .query_row([&entry.key.account_id], |r| r.get(0))
                .optional()?;
            if current_source.as_deref() != Some(entry.key.source_id.as_str()) {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            if stored(&tx, &entry.key)? != entry.after {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            super::archives::collect_effects(&tx, &entry.key, &mut effects)?;
            write_state(&tx, &entry.key, entry.before.as_deref())?;
            if let Some(archived_at) = entry.removed_archive_at.as_deref() {
                tx.prepare_cached(
                    "INSERT INTO message_archives (account_id, mailbox_source_id, archive_key, archived_at)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(account_id, mailbox_source_id, archive_key) DO UPDATE SET archived_at = excluded.archived_at",
                )?
                .execute(params![
                    entry.key.account_id,
                    entry.key.source_id,
                    entry.key.key,
                    archived_at
                ])?;
            }
            if let Some(snooze) = &entry.removed_snooze {
                super::snoozes::write_snooze(&tx, &entry.key, Some(snooze))?;
            }
        }
        tx.commit()?;
        Ok(effects)
    }
}

#[cfg(test)]
mod tests;
