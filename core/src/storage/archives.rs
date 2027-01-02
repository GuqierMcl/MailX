//! Local-only archive of inbox messages.
//! Organization follows an exact delivery or a confirmed provider object.
//! A local Sent copy keeps its outbox key until reconciliation.
use chrono::{SecondsFormat, Utc};
use rusqlite::{OptionalExtension, Transaction, params};
use std::collections::{BTreeSet, HashMap, HashSet};

use super::Storage;
use super::messages::verification_code_cutoff;
use crate::error::{AppError, ErrorCode};

/// The most messages one request may archive or unarchive.
pub(crate) const MAX_ARCHIVE_BATCH: usize = 500;

/// Account, mailbox source and archive key of a visible inbox message;
/// `None` when the id is not one.
fn inbox_key(
    tx: &Transaction<'_>,
    message_id: &str,
) -> Result<Option<(String, String, String)>, AppError> {
    let mut stmt = tx.prepare_cached(
        "SELECT m.account_id, m.mailbox_source_id,
                (SELECT archive_key FROM organization_keys WHERE message_id=m.id)
         FROM messages m
         JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
              AND f.mailbox_source_id = m.mailbox_source_id
         WHERE m.id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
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

/// Stable identity of one local archive state (multiple visible messages may share it).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ArchiveKey {
    pub account_id: String,
    pub(super) source_id: String,
    pub(super) key: String,
}

#[derive(Clone, Debug)]
pub(crate) struct ArchiveEntry {
    version: i64,
    pub key: ArchiveKey,
    before: Option<String>,
    after: Option<String>,
    removed_snooze: Option<super::snoozes::StoredSnooze>,
    removed_set_aside: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ArchiveEffects {
    pub account_ids: Vec<String>,
    /// Bounded hints. Consumers invalidate the account as well, so a batch
    /// with many copies does not require an unbounded event payload.
    pub email_ids: Vec<String>,
    pub changed_count: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct ArchiveChange {
    pub processed_count: u32,
    /// Ids a `partial` request skipped, in input order.
    pub skipped_ids: Vec<String>,
    pub touched_keys: BTreeSet<ArchiveKey>,
    pub entries: Vec<ArchiveEntry>,
    pub effects: ArchiveEffects,
    /// Accounts whose flag write-back worker should wake (e.g. `mark_read_on_archive`).
    pub wake_accounts: BTreeSet<String>,
}

fn stored(tx: &Transaction<'_>, key: &ArchiveKey) -> Result<Option<String>, AppError> {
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

fn write_state(
    tx: &Transaction<'_>,
    key: &ArchiveKey,
    value: Option<&str>,
) -> Result<(), AppError> {
    if let Some(value) = value {
        tx.prepare_cached(
            "INSERT INTO message_archives (account_id, mailbox_source_id, archive_key, archived_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(account_id, mailbox_source_id, archive_key) DO UPDATE SET archived_at = excluded.archived_at",
        )?
        .execute(params![key.account_id, key.source_id, key.key, value])?;
    } else {
        tx.prepare_cached(
            "DELETE FROM message_archives WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
        )?
        .execute(params![key.account_id, key.source_id, key.key])?;
    }
    Ok(())
}

const ARCHIVE_EFFECTS_BY_OBJECT_COUNT: &str = "SELECT COUNT(*)
    FROM messages m
    JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
    JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
    WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2 AND m.id IN (SELECT message_id FROM organization_objects WHERE account_id=?1 AND mailbox_source_id=?2 AND kind='gmail_message_id' AND value=?3)
      AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1 AND f.role = 'inbox'
      AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
      AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)";

const ARCHIVE_EFFECTS_BY_OBJECT_IDS: &str = "SELECT m.id
    FROM messages m
    JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
    JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
    WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2 AND m.id IN (SELECT message_id FROM organization_objects WHERE account_id=?1 AND mailbox_source_id=?2 AND kind='gmail_message_id' AND value=?3)
      AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1 AND f.role = 'inbox'
      AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
      AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
    ORDER BY m.id LIMIT ?4";

const ARCHIVE_EFFECTS_BY_ID_COUNT: &str = "SELECT COUNT(*)
    FROM messages m
    JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
    JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
    WHERE m.id = ?3
      AND m.account_id = ?1 AND m.mailbox_source_id = ?2
      AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1 AND f.role = 'inbox'
      AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
      AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)";

const ARCHIVE_EFFECTS_BY_ID_IDS: &str = "SELECT m.id
    FROM messages m
    JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
    JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
    WHERE m.id = ?3
      AND m.account_id = ?1 AND m.mailbox_source_id = ?2
      AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1 AND f.role = 'inbox'
      AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
      AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
    ORDER BY m.id LIMIT ?4";

/// All visible inbox copies sharing the key are affected. Count them, but
/// limit the ids carried by UI invalidation events to 500 across the batch.
pub(super) fn collect_effects(
    tx: &Transaction<'_>,
    key: &ArchiveKey,
    effects: &mut ArchiveEffects,
) -> Result<(), AppError> {
    let (count_sql, ids_sql, lookup_value) =
        if let Some(object_id) = key.key.strip_prefix("p:gmail_message_id:") {
            if object_id.is_empty() {
                return Ok(());
            }
            (
                ARCHIVE_EFFECTS_BY_OBJECT_COUNT,
                ARCHIVE_EFFECTS_BY_OBJECT_IDS,
                object_id,
            )
        } else if let Some(id) = key.key.strip_prefix("i:") {
            (ARCHIVE_EFFECTS_BY_ID_COUNT, ARCHIVE_EFFECTS_BY_ID_IDS, id)
        } else {
            return Ok(());
        };
    let count: u32 = tx
        .prepare_cached(count_sql)?
        .query_row(params![key.account_id, key.source_id, lookup_value], |r| {
            r.get(0)
        })?;
    effects.changed_count = effects.changed_count.saturating_add(count);
    if !effects.account_ids.contains(&key.account_id) {
        effects.account_ids.push(key.account_id.clone());
    }
    let remaining = 500usize.saturating_sub(effects.email_ids.len()) as u32;
    if remaining > 0 {
        let mut query = tx.prepare_cached(ids_sql)?;
        let ids = query.query_map(
            params![key.account_id, key.source_id, lookup_value, remaining],
            |r| r.get::<_, String>(0),
        )?;
        effects
            .email_ids
            .extend(ids.collect::<Result<Vec<_>, _>>()?);
    }
    Ok(())
}

fn apply_archive_keys_in_tx(
    tx: &Transaction<'_>,
    keys: BTreeSet<ArchiveKey>,
    processed_count: u32,
    skipped_ids: Vec<String>,
    archive: bool,
    backends: Option<&HashMap<String, super::AccountBackend>>,
) -> Result<ArchiveChange, AppError> {
    // Nanoseconds make persisted comparison useful as an additional guard.
    // The application also invalidates receipts on every later operation
    // touching a key, including no-ops and archive/unarchive round trips.
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true);
    let flag_stamp = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut change = ArchiveChange {
        processed_count,
        skipped_ids,
        touched_keys: keys,
        entries: Vec::new(),
        effects: ArchiveEffects::default(),
        wake_accounts: BTreeSet::new(),
    };
    for key in &change.touched_keys {
        let version = super::organization::decide(
            tx,
            &key.account_id,
            &key.source_id,
            &key.key,
            "inbox",
            !archive,
        )?;
        let before = stored(tx, key)?;
        if before.is_some() == archive {
            continue;
        }
        let after = archive.then(|| now.clone());
        collect_effects(tx, key, &mut change.effects)?;
        if let Some(backends) = backends {
            let copy_ids: Vec<String> =
                if let Some(object_id) = key.key.strip_prefix("p:gmail_message_id:") {
                    if object_id.is_empty() {
                        Vec::new()
                    } else {
                        let mut stmt = tx.prepare_cached(ARCHIVE_EFFECTS_BY_OBJECT_IDS)?;
                        stmt.query_map(
                            params![key.account_id, key.source_id, object_id, 500u32],
                            |r| r.get::<_, String>(0),
                        )?
                        .collect::<Result<Vec<_>, _>>()?
                    }
                } else if let Some(id) = key.key.strip_prefix("i:") {
                    let mut stmt = tx.prepare_cached(ARCHIVE_EFFECTS_BY_ID_IDS)?;
                    stmt.query_map(params![key.account_id, key.source_id, id, 500u32], |r| {
                        r.get::<_, String>(0)
                    })?
                    .collect::<Result<Vec<_>, _>>()?
                } else {
                    Vec::new()
                };
            for copy_id in copy_ids {
                if let Some((account_id, super::flag_changes::LocalChange::Queued)) =
                    super::flag_changes::mark_unread_message_in_tx(
                        tx,
                        backends,
                        &copy_id,
                        &flag_stamp,
                    )?
                {
                    change.wake_accounts.insert(account_id);
                }
            }
        }
        write_state(tx, key, after.as_deref())?;
        let removed_snooze = if archive {
            let existing = super::snoozes::stored(tx, key)?;
            if existing.is_some() {
                super::snoozes::delete_for_key(tx, key)?;
            }
            existing
        } else {
            None
        };
        let removed_set_aside = if archive {
            let existing = super::set_aside::stored(tx, key)?;
            if existing.is_some() {
                super::set_aside::delete_for_key(tx, key)?;
            }
            existing
        } else {
            None
        };
        change.entries.push(ArchiveEntry {
            version,
            key: key.clone(),
            before,
            after,
            removed_snooze,
            removed_set_aside,
        });
    }
    Ok(change)
}

impl Storage {
    /// Archives the messages locally; archiving one again changes nothing.
    #[cfg(test)]
    pub(crate) fn archive_messages(&mut self, message_ids: &[String]) -> Result<(), AppError> {
        self.change_archive(message_ids, true, false).map(|_| ())
    }

    #[cfg(test)]
    pub(crate) fn unarchive_messages(&mut self, message_ids: &[String]) -> Result<(), AppError> {
        self.change_archive(message_ids, false, false).map(|_| ())
    }

    /// Validates the complete batch and changes all keys in one transaction.
    ///
    /// Without `partial` an id that is not a visible inbox message fails the
    /// whole batch with `notFound`. With it such ids are skipped and listed in
    /// input order; only when every id is skipped is the batch `notFound`.
    #[cfg(test)]
    pub(crate) fn change_archive(
        &mut self,
        message_ids: &[String],
        archive: bool,
        partial: bool,
    ) -> Result<ArchiveChange, AppError> {
        self.change_archive_with(message_ids, archive, partial, false)
    }

    /// Like [`Self::change_archive`]; when `archive && mark_read`, also marks
    /// matching visible unread inbox copies as read in the same transaction.
    pub(crate) fn change_archive_with(
        &mut self,
        message_ids: &[String],
        archive: bool,
        partial: bool,
        mark_read: bool,
    ) -> Result<ArchiveChange, AppError> {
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
        let backends = if archive && mark_read {
            Some(self.account_backend_map()?)
        } else {
            None
        };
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
        let processed_count = (ids.len() - skipped_ids.len()) as u32;
        let change = apply_archive_keys_in_tx(
            &tx,
            keys,
            processed_count,
            skipped_ids,
            archive,
            backends.as_ref(),
        )?;
        tx.commit()?;
        Ok(change)
    }

    /// Archives every visible inbox message matching the request in a single undoable batch.
    pub(crate) fn archive_inbox_category(
        &mut self,
        request: &crate::mail::ArchiveInboxCategoryRequest,
        mark_read: bool,
    ) -> Result<ArchiveChange, AppError> {
        let backends = if mark_read {
            Some(self.account_backend_map()?)
        } else {
            None
        };
        let tx = self.db.transaction()?;
        let account_ids = request
            .account_ids
            .as_ref()
            .map(super::encode)
            .transpose()?;
        let mut values: Vec<rusqlite::types::Value> = vec![
            request.category.as_db_str().to_owned().into(),
            account_ids.into(),
        ];
        let mut extra = String::new();
        if let Some(aid) = &request.account_id {
            let exists: bool = tx
                .prepare_cached("SELECT EXISTS (SELECT 1 FROM accounts WHERE id = ?1)")?
                .query_row([aid], |r| r.get(0))?;
            if !exists {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            extra.push_str(" AND m.account_id = ?");
            values.push(aid.clone().into());
        }
        let presence = super::messages::QueryTablePresence::load(&tx)?;
        if request.focused_only {
            extra.push_str(&format!(
                " AND NOT {}",
                presence.cat.in_main_list_sql("m", "f")
            ));
            values.push(verification_code_cutoff().into());
        }
        let cat_expr = presence.cat.effective_category_sql("m");
        let mut guards = String::new();
        if presence.has_deletions {
            guards.push_str(
                " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)",
            );
        }
        if presence.has_moves {
            guards.push_str(
                " AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)",
            );
        }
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
            "SELECT DISTINCT m.account_id, m.mailbox_source_id,
                    (SELECT archive_key FROM organization_keys WHERE message_id=m.id)
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             CROSS JOIN messages m INDEXED BY messages_by_folder ON m.folder_id = f.id
             WHERE f.selectable = 1 AND f.origin = 'remote' AND f.role = 'inbox'
               AND m.account_id = f.account_id AND m.mailbox_source_id = f.mailbox_source_id
               AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions){guards}
               AND {cat_expr} = ?1
               AND (?2 IS NULL OR m.account_id IN (SELECT value FROM json_each(?2))){extra}",
        );
        let keys: BTreeSet<ArchiveKey> = {
            let mut stmt = tx.prepare(&sql)?;
            stmt.query_map(rusqlite::params_from_iter(values), |row| {
                Ok(ArchiveKey {
                    account_id: row.get(0)?,
                    source_id: row.get(1)?,
                    key: row.get(2)?,
                })
            })?
            .collect::<Result<_, _>>()?
        };
        if keys.is_empty() {
            tx.commit()?;
            return Ok(ArchiveChange {
                processed_count: 0,
                skipped_ids: Vec::new(),
                touched_keys: BTreeSet::new(),
                entries: Vec::new(),
                effects: ArchiveEffects::default(),
                wake_accounts: BTreeSet::new(),
            });
        }
        let processed_count = u32::try_from(keys.len()).unwrap_or(u32::MAX);
        let change = apply_archive_keys_in_tx(
            &tx,
            keys,
            processed_count,
            Vec::new(),
            true,
            backends.as_ref(),
        )?;
        tx.commit()?;
        Ok(change)
    }

    /// Restore only keys changed by this receipt. Any stale state refuses the
    /// whole restore. The application additionally checks its live generation.
    pub(crate) fn restore_archive(
        &mut self,
        entries: &[ArchiveEntry],
    ) -> Result<ArchiveEffects, AppError> {
        let tx = self.db.transaction()?;
        let mut effects = ArchiveEffects::default();
        // One account usually owns most of a batch; read its source once.
        let mut account_sources: HashMap<String, Option<String>> = HashMap::new();
        for entry in entries {
            if let std::collections::hash_map::Entry::Vacant(slot) =
                account_sources.entry(entry.key.account_id.clone())
            {
                let source: Option<String> = tx
                    .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
                    .query_row([&entry.key.account_id], |r| r.get(0))
                    .optional()?;
                slot.insert(source);
            }
            let current_source = account_sources
                .get(&entry.key.account_id)
                .cloned()
                .flatten();
            if current_source.as_deref() != Some(entry.key.source_id.as_str()) {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            super::organization::undo(
                &tx,
                &entry.key,
                "inbox",
                entry.version,
                entry.before.is_none(),
            )?;
            if stored(&tx, &entry.key)? != entry.after {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            collect_effects(&tx, &entry.key, &mut effects)?;
            write_state(&tx, &entry.key, entry.before.as_deref())?;
            if let Some(snooze) = &entry.removed_snooze {
                super::snoozes::write_snooze(&tx, &entry.key, Some(snooze))?;
            }
            if let Some(set_aside_at) = entry.removed_set_aside.as_deref() {
                super::set_aside::write_state(&tx, &entry.key, Some(set_aside_at))?;
            }
        }
        tx.commit()?;
        Ok(effects)
    }
}

#[cfg(test)]
mod tests;
