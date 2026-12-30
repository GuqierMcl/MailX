//! Local-only snooze and reminder state of inbox messages.
//!
//! Mirroring `message_archives`, snoozing never touches the server: the message
//! stays in INBOX remotely and MailX hides it locally until `snoozed_until`.
//! When due, `wake_due_snoozes` clears `snoozed_until`, stamps `awakened_at`
//! and leaves `reminder_dismissed = 0` so the email resurfaces at the top of
//! Inbox with a calm pending-reminder cue until the user opens or acts on it.

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};

use super::Storage;
use super::archives::{ArchiveEffects, ArchiveKey, MAX_ARCHIVE_BATCH};
use crate::error::{AppError, ErrorCode};
use crate::mail::MailAddress;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredSnooze {
    pub(crate) snoozed_at: String,
    pub(crate) snoozed_until: Option<String>,
    pub(crate) awakened_at: Option<String>,
    pub(crate) notified_at: Option<String>,
    pub(crate) reminder_dismissed: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct SnoozeEntry {
    pub(crate) key: ArchiveKey,
    before_snooze: Option<StoredSnooze>,
    after_snooze: Option<StoredSnooze>,
    removed_archive_at: Option<String>,
    removed_set_aside: Option<String>,
}

impl SnoozeEntry {
    pub(super) fn dismissed(key: ArchiveKey, before: StoredSnooze, after: StoredSnooze) -> Self {
        Self {
            key,
            before_snooze: Some(before),
            after_snooze: Some(after),
            removed_archive_at: None,
            removed_set_aside: None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SnoozeChange {
    pub(crate) processed_count: u32,
    pub(crate) skipped_ids: Vec<String>,
    pub(crate) touched_keys: BTreeSet<ArchiveKey>,
    pub(crate) entries: Vec<SnoozeEntry>,
    pub(crate) effects: ArchiveEffects,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AwakenedSnooze {
    pub(crate) account_id: String,
    pub(crate) email_id: String,
    pub(crate) from: MailAddress,
    pub(crate) subject: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SnoozeLookup {
    pub(crate) snoozed_until: Option<String>,
    pub(crate) awakened_at: Option<String>,
    pub(crate) reminder_dismissed: bool,
}

pub(super) fn inbox_key(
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

pub(super) fn stored(
    tx: &Transaction<'_>,
    key: &ArchiveKey,
) -> Result<Option<StoredSnooze>, AppError> {
    let mut stmt = tx.prepare_cached(
        "SELECT snoozed_at, snoozed_until, awakened_at, notified_at, reminder_dismissed
         FROM message_snoozes
         WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
    )?;
    Ok(stmt
        .query_row(params![key.account_id, key.source_id, key.key], |r| {
            Ok(StoredSnooze {
                snoozed_at: r.get(0)?,
                snoozed_until: r.get(1)?,
                awakened_at: r.get(2)?,
                notified_at: r.get(3)?,
                reminder_dismissed: r.get::<_, i64>(4)? != 0,
            })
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

pub(super) fn write_snooze(
    tx: &Transaction<'_>,
    key: &ArchiveKey,
    value: Option<&StoredSnooze>,
) -> Result<(), AppError> {
    if let Some(value) = value {
        tx.prepare_cached(
            "INSERT INTO message_snoozes
                (account_id, mailbox_source_id, archive_key, snoozed_at, snoozed_until, awakened_at, notified_at, reminder_dismissed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(account_id, mailbox_source_id, archive_key) DO UPDATE SET
                snoozed_at = excluded.snoozed_at,
                snoozed_until = excluded.snoozed_until,
                awakened_at = excluded.awakened_at,
                notified_at = excluded.notified_at,
                reminder_dismissed = excluded.reminder_dismissed",
        )?
        .execute(params![
            key.account_id,
            key.source_id,
            key.key,
            value.snoozed_at,
            value.snoozed_until,
            value.awakened_at,
            value.notified_at,
            i64::from(value.reminder_dismissed),
        ])?;
    } else {
        tx.prepare_cached(
            "DELETE FROM message_snoozes WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
        )?
        .execute(params![key.account_id, key.source_id, key.key])?;
    }
    Ok(())
}

pub(super) fn delete_for_key(tx: &Transaction<'_>, key: &ArchiveKey) -> Result<(), AppError> {
    tx.prepare_cached(
        "DELETE FROM message_snoozes WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
    )?
    .execute(params![key.account_id, key.source_id, key.key])?;
    Ok(())
}

pub(super) fn clear_for_message(tx: &Transaction<'_>, message_id: &str) -> Result<(), AppError> {
    tx.prepare_cached(
        "DELETE FROM message_snoozes WHERE (account_id, mailbox_source_id, archive_key) IN (
           SELECT m.account_id, m.mailbox_source_id,
                  CASE WHEN COALESCE(m.message_id_header, '') <> '' THEN 'm:' || m.message_id_header
                       ELSE 'i:' || m.id END
           FROM messages m WHERE m.id = ?1)",
    )?
    .execute([message_id])?;
    Ok(())
}

/// Removes a message's snooze row once no remaining present inbox copy in the
/// same account and mailbox source still shares its archive key.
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
            "DELETE FROM message_snoozes
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
        )?
        .execute(params![account_id, source_id, archive_key])?;
    }
    Ok(())
}

/// Clears active snoozes on sibling inbox messages when a newer reply arrives
/// in the same conversation, so the thread resurfaces together.
pub(super) fn clear_active_for_conversation(
    tx: &Transaction<'_>,
    account_id: &str,
    conversation_id: &str,
    new_message_id: &str,
    new_received_at: &str,
) -> Result<usize, AppError> {
    let is_inbox: bool = tx
        .prepare_cached(
            "SELECT EXISTS (
                SELECT 1 FROM messages m
                JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                     AND f.mailbox_source_id = m.mailbox_source_id
                WHERE m.id = ?1 AND m.remote_state = 'present' AND f.role = 'inbox' AND f.selectable = 1
            )",
        )?
        .query_row([new_message_id], |r| r.get(0))?;
    if !is_inbox {
        return Ok(0);
    }
    let deleted = tx
        .prepare_cached(
            "DELETE FROM message_snoozes
             WHERE account_id = ?1 AND snoozed_until IS NOT NULL AND snoozed_at <= ?4
               AND (mailbox_source_id, archive_key) IN (
                   SELECT m.mailbox_source_id,
                          CASE WHEN COALESCE(m.message_id_header, '') <> ''
                               THEN 'm:' || m.message_id_header ELSE 'i:' || m.id END
                   FROM messages m
                   JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                   JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                        AND f.mailbox_source_id = m.mailbox_source_id
                   WHERE m.account_id = ?1 AND m.conversation_id = ?2 AND m.id <> ?3
                     AND m.remote_state = 'present' AND f.role = 'inbox' AND f.selectable = 1
               )",
        )?
        .execute(params![
            account_id,
            conversation_id,
            new_message_id,
            new_received_at
        ])?;
    Ok(deleted)
}

impl Storage {
    pub(crate) fn has_any_snoozes(&self) -> Result<bool, AppError> {
        Ok(self
            .db
            .prepare_cached("SELECT EXISTS (SELECT 1 FROM message_snoozes)")?
            .query_row([], |r| r.get(0))?)
    }

    pub(crate) fn has_awakened_snoozes(&self) -> Result<bool, AppError> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM message_snoozes WHERE snoozed_until IS NULL AND awakened_at IS NOT NULL)",
            )?
            .query_row([], |r| r.get(0))?)
    }

    /// Batch lookup of snooze metadata for already-fetched message ids.
    /// Zero queries when `message_snoozes` is empty.
    pub(crate) fn lookup_snoozes_for_ids(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, SnoozeLookup>, AppError> {
        if ids.is_empty() || !self.has_any_snoozes()? {
            return Ok(HashMap::new());
        }
        let encoded = super::encode(&ids)?;
        let mut stmt = self.db.prepare_cached(
            "SELECT m.id, s.snoozed_until, s.awakened_at, s.reminder_dismissed
             FROM messages m
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                  AND f.mailbox_source_id = m.mailbox_source_id
             JOIN message_snoozes s ON s.account_id = m.account_id
                  AND s.mailbox_source_id = m.mailbox_source_id
                  AND s.archive_key = CASE WHEN COALESCE(m.message_id_header, '') <> ''
                                           THEN 'm:' || m.message_id_header ELSE 'i:' || m.id END
             WHERE m.id IN (SELECT value FROM json_each(?1))
               AND m.remote_state = 'present' AND f.selectable = 1 AND f.role = 'inbox'
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
               AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)",
        )?;
        let mut map = HashMap::new();
        let rows = stmt.query_map([encoded], |row| {
            Ok((
                row.get::<_, String>(0)?,
                SnoozeLookup {
                    snoozed_until: row.get(1)?,
                    awakened_at: row.get(2)?,
                    reminder_dismissed: row.get::<_, i64>(3)? != 0,
                },
            ))
        })?;
        for entry in rows {
            let (id, info) = entry?;
            map.insert(id, info);
        }
        Ok(map)
    }

    /// Snoozes (`snoozed_until = Some(...)`) or unsnoozes (`None`) a batch of
    /// visible inbox messages in one transaction.
    pub(crate) fn change_snooze(
        &mut self,
        message_ids: &[String],
        snoozed_until: Option<&str>,
        partial: bool,
        now: &str,
    ) -> Result<SnoozeChange, AppError> {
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
        let mut change = SnoozeChange {
            processed_count: (ids.len() - skipped_ids.len()) as u32,
            skipped_ids,
            touched_keys: keys,
            entries: Vec::new(),
            effects: ArchiveEffects::default(),
        };
        for key in &change.touched_keys {
            let before_snooze = stored(&tx, key)?;
            let after_snooze = snoozed_until.map(|until| StoredSnooze {
                snoozed_at: now.to_owned(),
                snoozed_until: Some(until.to_owned()),
                awakened_at: None,
                notified_at: None,
                reminder_dismissed: false,
            });
            let removed_archive_at = if snoozed_until.is_some() {
                stored_archive(&tx, key)?
            } else {
                None
            };
            let removed_set_aside = if snoozed_until.is_some() {
                super::set_aside::stored(&tx, key)?
            } else {
                None
            };
            // Unsnoozing a message that isn't snoozed is a no-op.
            if before_snooze.is_none() && after_snooze.is_none() {
                continue;
            }
            // Re-snoozing to the exact same timestamp without archive/set-aside removal is a no-op.
            if before_snooze
                .as_ref()
                .and_then(|s| s.snoozed_until.as_deref())
                == snoozed_until
                && before_snooze
                    .as_ref()
                    .is_some_and(|s| s.awakened_at.is_none())
                && removed_archive_at.is_none()
                && removed_set_aside.is_none()
            {
                continue;
            }
            super::archives::collect_effects(&tx, key, &mut change.effects)?;
            write_snooze(&tx, key, after_snooze.as_ref())?;
            if removed_archive_at.is_some() {
                tx.prepare_cached(
                    "DELETE FROM message_archives WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
                )?
                .execute(params![key.account_id, key.source_id, key.key])?;
            }
            if removed_set_aside.is_some() {
                super::set_aside::delete_for_key(&tx, key)?;
            }
            change.entries.push(SnoozeEntry {
                key: key.clone(),
                before_snooze,
                after_snooze,
                removed_archive_at,
                removed_set_aside,
            });
        }
        tx.commit()?;
        Ok(change)
    }

    /// Restores the exact snooze & archive states changed by a prior snooze receipt.
    pub(crate) fn restore_snooze(
        &mut self,
        entries: &[SnoozeEntry],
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
            if stored(&tx, &entry.key)? != entry.after_snooze {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            super::archives::collect_effects(&tx, &entry.key, &mut effects)?;
            write_snooze(&tx, &entry.key, entry.before_snooze.as_ref())?;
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
            if let Some(set_aside_at) = entry.removed_set_aside.as_deref() {
                super::set_aside::write_state(&tx, &entry.key, Some(set_aside_at))?;
            }
        }
        tx.commit()?;
        Ok(effects)
    }

    /// Dismisses the pending-reminder marker on awakened inbox messages while
    /// keeping `awakened_at` so they stay calmly in place in Today's Inbox.
    pub(crate) fn acknowledge_snooze_by_ids(
        &mut self,
        message_ids: &[String],
    ) -> Result<ArchiveEffects, AppError> {
        if message_ids.is_empty() || !self.has_awakened_snoozes()? {
            return Ok(ArchiveEffects::default());
        }
        let tx = self.db.transaction()?;
        let mut effects = ArchiveEffects::default();
        let mut keys = BTreeSet::new();
        for id in message_ids {
            if let Some((account_id, source_id, key)) = inbox_key(&tx, id)? {
                keys.insert(ArchiveKey {
                    account_id,
                    source_id,
                    key,
                });
            }
        }
        for key in &keys {
            let changed = tx
                .prepare_cached(
                    "UPDATE message_snoozes SET reminder_dismissed = 1
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3
                       AND snoozed_until IS NULL AND reminder_dismissed = 0",
                )?
                .execute(params![key.account_id, key.source_id, key.key])?;
            if changed > 0 {
                super::archives::collect_effects(&tx, key, &mut effects)?;
            }
        }
        tx.commit()?;
        Ok(effects)
    }

    /// Marks or unmarks inbox messages as dismissed from the Now page's
    /// "Awaiting reply" module (`message_reply_dismissals`, migration 0076).
    pub(crate) fn set_reply_dismissed(
        &mut self,
        message_ids: &[String],
        dismissed: bool,
        now: &str,
    ) -> Result<ArchiveEffects, AppError> {
        if message_ids.is_empty() {
            return Ok(ArchiveEffects::default());
        }
        let tx = self.db.transaction()?;
        let mut effects = ArchiveEffects::default();
        let mut keys = BTreeSet::new();
        for id in message_ids {
            if let Some((account_id, source_id, key)) = inbox_key(&tx, id)? {
                keys.insert(ArchiveKey {
                    account_id,
                    source_id,
                    key,
                });
            }
        }
        for key in &keys {
            let changed = if dismissed {
                tx.prepare_cached(
                    "INSERT OR REPLACE INTO message_reply_dismissals
                        (account_id, mailbox_source_id, archive_key, dismissed_at)
                     VALUES (?1, ?2, ?3, ?4)",
                )?
                .execute(params![key.account_id, key.source_id, key.key, now])?
            } else {
                tx.prepare_cached(
                    "DELETE FROM message_reply_dismissals
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
                )?
                .execute(params![key.account_id, key.source_id, key.key])?
            };
            if changed > 0 {
                super::archives::collect_effects(&tx, key, &mut effects)?;
            }
        }
        tx.commit()?;
        Ok(effects)
    }

    pub(crate) fn next_snooze_due(&self) -> Result<Option<String>, AppError> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT MIN(snoozed_until) FROM message_snoozes WHERE snoozed_until IS NOT NULL",
            )?
            .query_row([], |r| r.get(0))?)
    }

    /// Wakes all snoozed messages whose `snoozed_until <= now`, transitioning
    /// them to awakened (`snoozed_until = NULL, awakened_at = now, reminder_dismissed = 0`).
    pub(crate) fn wake_due_snoozes(&mut self, now: &str) -> Result<Vec<AwakenedSnooze>, AppError> {
        let tx = self.db.transaction()?;
        let awakened = wake_due_snoozes_in_tx(&tx, now)?;
        tx.commit()?;
        Ok(awakened)
    }
}

pub(super) fn wake_due_snoozes_in_tx(
    tx: &rusqlite::Connection,
    now: &str,
) -> Result<Vec<AwakenedSnooze>, AppError> {
    let due_keys: Vec<(String, String, String)> = {
        let mut stmt = tx.prepare_cached(
            "SELECT account_id, mailbox_source_id, archive_key FROM message_snoozes
             WHERE snoozed_until IS NOT NULL AND snoozed_until <= ?1
             ORDER BY snoozed_until ASC, archive_key ASC",
        )?;
        stmt.query_map([now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?
    };
    if due_keys.is_empty() {
        return Ok(Vec::new());
    }
    let mut awakened = Vec::new();
    let mut seen_ids = HashSet::new();
    for (account_id, source_id, key) in &due_keys {
        tx.prepare_cached(
            "UPDATE message_snoozes
             SET snoozed_until = NULL, awakened_at = ?4, notified_at = NULL, reminder_dismissed = 0
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3
               AND snoozed_until IS NOT NULL AND snoozed_until <= ?4",
        )?
        .execute(params![account_id, source_id, key, now])?;

        if let Some(header) = key.strip_prefix("m:") {
            if !header.is_empty() {
                let mut stmt = tx.prepare_cached(
                    "SELECT m.id, m.account_id, m.from_name, m.from_address, m.subject, m.received_at
                     FROM messages m INDEXED BY messages_by_message_id
                     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                     JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                          AND f.mailbox_source_id = m.mailbox_source_id
                     WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                       AND m.message_id_header = ?3
                       AND +m.remote_state = 'present' AND f.selectable = 1 AND f.role = 'inbox'
                       AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                       AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)",
                )?;
                let mut rows = stmt
                    .query_map(params![account_id, source_id, header], |r| {
                        Ok((
                            r.get::<_, String>(5)?,
                            AwakenedSnooze {
                                email_id: r.get(0)?,
                                account_id: r.get(1)?,
                                from: MailAddress {
                                    name: r.get(2)?,
                                    address: r.get(3)?,
                                },
                                subject: r.get(4)?,
                            },
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.email_id.cmp(&a.1.email_id)));
                for (_, item) in rows {
                    if seen_ids.insert(item.email_id.clone()) {
                        awakened.push(item);
                    }
                }
            }
        } else if let Some(msg_id) = key.strip_prefix("i:") {
            let mut stmt = tx.prepare_cached(
                "SELECT m.id, m.account_id, m.from_name, m.from_address, m.subject
                 FROM messages m
                 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                      AND f.mailbox_source_id = m.mailbox_source_id
                 WHERE m.id = ?3 AND m.account_id = ?1 AND m.mailbox_source_id = ?2
                   AND COALESCE(m.message_id_header, '') = ''
                   AND m.remote_state = 'present' AND f.selectable = 1 AND f.role = 'inbox'
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                   AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)",
            )?;
            if let Some(item) = stmt
                .query_row(params![account_id, source_id, msg_id], |r| {
                    Ok(AwakenedSnooze {
                        email_id: r.get(0)?,
                        account_id: r.get(1)?,
                        from: MailAddress {
                            name: r.get(2)?,
                            address: r.get(3)?,
                        },
                        subject: r.get(4)?,
                    })
                })
                .optional()?
                && seen_ids.insert(item.email_id.clone())
            {
                awakened.push(item);
            }
        }
    }
    Ok(awakened)
}

#[cfg(test)]
mod tests;
