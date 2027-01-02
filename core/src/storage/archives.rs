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
    pub move_batch_ids: Vec<String>,
    pub effects: ArchiveEffects,
    /// Accounts whose flag or move write-back worker should wake.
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
        move_batch_ids: Vec::new(),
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

fn restore_archive_in_tx(
    tx: &Transaction<'_>,
    entries: &[ArchiveEntry],
) -> Result<ArchiveEffects, AppError> {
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
            tx,
            &entry.key,
            "inbox",
            entry.version,
            entry.before.is_none(),
        )?;
        if stored(tx, &entry.key)? != entry.after {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        collect_effects(tx, &entry.key, &mut effects)?;
        write_state(tx, &entry.key, entry.before.as_deref())?;
        if let Some(snooze) = &entry.removed_snooze {
            super::snoozes::write_snooze(tx, &entry.key, Some(snooze))?;
        }
        if let Some(set_aside_at) = entry.removed_set_aside.as_deref() {
            super::set_aside::write_state(tx, &entry.key, Some(set_aside_at))?;
        }
    }
    Ok(effects)
}

/// SQL selecting up to one chunk of visible unarchived inbox keys for a
/// `(lower_from_address, account_id)` target, pinned to `messages_by_sender`.
pub(super) fn archive_inbox_senders_chunk_sql(
    presence: &super::messages::QueryTablePresence,
) -> String {
    let mut guards = String::new();
    if presence.has_deletions {
        guards.push_str(
            " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)",
        );
    }
    if presence.has_moves {
        guards
            .push_str(" AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)");
    }
    if presence.has_archives {
        guards.push_str(&format!(" AND NOT {}", presence.archived_sql("m", "f")));
    }
    format!(
        "SELECT m.id, m.account_id, m.mailbox_source_id, m.folder_id,
                (SELECT archive_key FROM organization_keys WHERE message_id = m.id)
         FROM messages m INDEXED BY messages_by_sender
         CROSS JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
         CROSS JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
         WHERE lower(m.from_address) = ?1
           AND m.account_id = ?2
           AND m.remote_state = 'present'
           AND m.sync_link_state <> 'local_only'
           AND f.selectable = 1
           AND f.role = 'inbox'
           AND f.move_retention = 0
           AND m.id NOT IN (SELECT message_id FROM message_move_resolutions){guards}
         LIMIT ?3"
    )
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
    #[cfg(test)]
    pub(crate) fn change_archive_with(
        &mut self,
        message_ids: &[String],
        archive: bool,
        partial: bool,
        mark_read: bool,
    ) -> Result<ArchiveChange, AppError> {
        self.change_archive_with_policy(
            message_ids,
            archive,
            partial,
            mark_read,
            &crate::settings::ArchivePolicy::default(),
            Utc::now(),
            chrono::Duration::zero(),
        )
    }

    /// Restore only keys changed by this receipt. Any stale state refuses the
    /// whole restore. The application additionally checks its live generation.
    #[cfg(test)]
    pub(crate) fn restore_archive(
        &mut self,
        entries: &[ArchiveEntry],
    ) -> Result<ArchiveEffects, AppError> {
        let tx = self.db.transaction()?;
        let effects = restore_archive_in_tx(&tx, entries)?;
        tx.commit()?;
        Ok(effects)
    }

    /// Archives or unarchives messages according to `policy` inside a single
    /// atomic `IMMEDIATE` transaction:
    /// - When `archive == true`, inbox messages on accounts with `ArchiveMode::Server`
    ///   and a resolved server archive folder are queued for server move; other
    ///   accounts use local `message_archives`.
    /// - When `archive == false`, inbox messages clear local `message_archives`
    ///   (regardless of current mode), while messages in a server archive folder
    ///   (or non-Inbox/Sent/Drafts/Trash/Junk `\All` messages on Gmail) are queued
    ///   for a server move back to `INBOX`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn change_archive_with_policy(
        &mut self,
        message_ids: &[String],
        archive: bool,
        partial: bool,
        mark_read: bool,
        policy: &crate::settings::ArchivePolicy,
        now: chrono::DateTime<Utc>,
        move_delay: chrono::Duration,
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

        let backends = self.account_backend_map()?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut local_keys: BTreeSet<ArchiveKey> = BTreeSet::new();
        let mut local_count: u32 = 0;
        let mut server_moves: std::collections::BTreeMap<
            (String, String),
            Vec<(String, ArchiveKey)>,
        > = std::collections::BTreeMap::new();
        let mut skipped_ids: Vec<String> = Vec::new();
        let mut archive_target_cache: HashMap<String, Option<(String, bool)>> = HashMap::new();
        let mut inbox_folder_cache: HashMap<String, Option<String>> = HashMap::new();

        for id in &ids {
            let row: Option<(String, String, String, String, String, String, String)> = tx
                .prepare_cached(
                    "SELECT m.account_id, m.mailbox_source_id, m.folder_id, f.role, f.origin, f.attributes,
                            (SELECT archive_key FROM organization_keys WHERE message_id = m.id)
                     FROM messages m
                     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                     JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                          AND f.mailbox_source_id = m.mailbox_source_id
                     WHERE m.id = ?1 AND m.remote_state = 'present'
                       AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                       AND f.selectable = 1 AND f.move_retention = 0
                       AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                       AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)",
                )?
                .query_row([*id], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                })
                .optional()?;
            let Some((account_id, source_id, folder_id, role, origin, attrs, archive_key)) = row
            else {
                if partial {
                    skipped_ids.push((*id).to_owned());
                    continue;
                }
                return Err(AppError::new(ErrorCode::NotFound));
            };
            let key = ArchiveKey {
                account_id: account_id.clone(),
                source_id: source_id.clone(),
                key: archive_key,
            };

            if archive {
                if role != "inbox" {
                    if partial {
                        skipped_ids.push((*id).to_owned());
                        continue;
                    }
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                let server_target = if policy.mode_for(&account_id)
                    == crate::settings::ArchiveMode::Server
                {
                    if let Some(cached) = archive_target_cache.get(&account_id) {
                        cached.clone()
                    } else {
                        let resolved = Storage::resolve_server_archive_folder_in(&tx, &account_id)?;
                        archive_target_cache.insert(account_id.clone(), resolved.clone());
                        resolved
                    }
                } else {
                    None
                };
                if let Some((target_folder_id, _)) = server_target
                    && target_folder_id != folder_id
                {
                    // Keep any existing local `message_archives` row intact until
                    // `settlement::finish_landing` confirms the move so a cancelled
                    // or returned move never loses local archive state.
                    server_moves
                        .entry((account_id, target_folder_id))
                        .or_default()
                        .push(((*id).to_owned(), key));
                } else {
                    local_keys.insert(key);
                    local_count = local_count.saturating_add(1);
                }
            } else if role == "inbox" {
                local_keys.insert(key);
                local_count = local_count.saturating_add(1);
            } else if origin == "remote"
                && backends
                    .get(&account_id)
                    .is_some_and(|b| b.capabilities.supports_server_move)
            {
                let server_target = if let Some(cached) = archive_target_cache.get(&account_id) {
                    cached.clone()
                } else {
                    let resolved = Storage::resolve_server_archive_folder_in(&tx, &account_id)?;
                    archive_target_cache.insert(account_id.clone(), resolved.clone());
                    resolved
                };
                let folder_is_all_mail = super::folders::has_all_mail_attr(&attrs);
                let is_archive_candidate = role == "archive"
                    || server_target
                        .as_ref()
                        .is_some_and(|(target_id, _)| target_id == &folder_id);
                let is_archive_folder = if !is_archive_candidate {
                    false
                } else if !folder_is_all_mail {
                    true
                } else {
                    let blocked_by_sibling: bool = tx
                        .prepare_cached(
                            "SELECT EXISTS (
                                 SELECT 1 FROM label_display_links l
                                 CROSS JOIN messages sm ON sm.id = l.sibling_id
                                 CROSS JOIN folders sf ON sf.id = COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = sm.id), sm.folder_id)
                                      AND sf.account_id = sm.account_id AND sf.mailbox_source_id = sm.mailbox_source_id
                                 WHERE l.message_id = ?1
                                   AND sm.remote_state = 'present'
                                   AND sm.id NOT IN (SELECT message_id FROM message_move_resolutions)
                                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = sm.id)
                                   AND sf.selectable = 1 AND sf.move_retention = 0
                                   AND (
                                       sf.role IN ('inbox', 'sent', 'drafts', 'trash', 'junk')
                                       OR EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = sm.id)
                                   )
                             )",
                        )?
                        .query_row([*id], |r| r.get(0))?;
                    !blocked_by_sibling
                };
                let inbox_folder = if is_archive_folder {
                    if let Some(cached) = inbox_folder_cache.get(&account_id) {
                        cached.clone()
                    } else {
                        let resolved = Storage::resolve_remote_inbox_folder_in(&tx, &account_id)?;
                        inbox_folder_cache.insert(account_id.clone(), resolved.clone());
                        resolved
                    }
                } else {
                    None
                };
                if let Some(inbox_folder_id) = inbox_folder
                    && inbox_folder_id != folder_id
                {
                    server_moves
                        .entry((account_id, inbox_folder_id))
                        .or_default()
                        .push(((*id).to_owned(), key));
                } else if partial {
                    skipped_ids.push((*id).to_owned());
                } else {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
            } else if partial {
                skipped_ids.push((*id).to_owned());
            } else {
                return Err(AppError::new(ErrorCode::NotFound));
            }
        }

        if local_keys.is_empty() && server_moves.is_empty() {
            return Err(AppError::new(ErrorCode::NotFound));
        }

        let mut combined = ArchiveChange {
            processed_count: 0,
            skipped_ids,
            touched_keys: BTreeSet::new(),
            entries: Vec::new(),
            move_batch_ids: Vec::new(),
            effects: ArchiveEffects::default(),
            wake_accounts: BTreeSet::new(),
        };

        if !local_keys.is_empty() {
            let flag_backends = if archive && mark_read {
                Some(&backends)
            } else {
                None
            };
            let local_change = apply_archive_keys_in_tx(
                &tx,
                local_keys,
                local_count,
                Vec::new(),
                archive,
                flag_backends,
            )?;
            combined.processed_count = combined
                .processed_count
                .saturating_add(local_change.processed_count);
            combined.touched_keys.extend(local_change.touched_keys);
            combined.entries.extend(local_change.entries);
            combined.wake_accounts.extend(local_change.wake_accounts);
            combined.effects.changed_count = combined
                .effects
                .changed_count
                .saturating_add(local_change.effects.changed_count);
            for aid in local_change.effects.account_ids {
                if !combined.effects.account_ids.contains(&aid) {
                    combined.effects.account_ids.push(aid);
                }
            }
            for eid in local_change.effects.email_ids {
                if combined.effects.email_ids.len() < 500 {
                    combined.effects.email_ids.push(eid);
                }
            }
        }

        let flag_stamp = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        for ((account_id, target_folder_id), items) in server_moves {
            let sub_ids: Vec<String> = items.iter().map(|(id, _)| id.clone()).collect();
            for (_, key) in items {
                combined.touched_keys.insert(key);
            }
            if archive && mark_read {
                for copy_id in &sub_ids {
                    if let Some((wake_acct, super::flag_changes::LocalChange::Queued)) =
                        super::flag_changes::mark_unread_message_in_tx(
                            &tx,
                            &backends,
                            copy_id,
                            &flag_stamp,
                        )?
                    {
                        combined.wake_accounts.insert(wake_acct);
                    }
                }
            }
            let scheduled = super::moves::schedule_move_in_tx(
                &tx,
                &backends,
                &sub_ids,
                &target_folder_id,
                super::moves::MoveMode::All,
                now,
                move_delay,
            )?;
            if !scheduled.immediate {
                combined.move_batch_ids.push(scheduled.batch_id);
                combined.wake_accounts.insert(account_id.clone());
            }
            let count = u32::try_from(sub_ids.len()).unwrap_or(u32::MAX);
            combined.processed_count = combined.processed_count.saturating_add(count);
            combined.effects.changed_count = combined.effects.changed_count.saturating_add(count);
            if !combined.effects.account_ids.contains(&account_id) {
                combined.effects.account_ids.push(account_id);
            }
            for eid in sub_ids {
                if combined.effects.email_ids.len() < 500 {
                    combined.effects.email_ids.push(eid);
                }
            }
        }

        tx.commit()?;
        Ok(combined)
    }

    /// Archives every visible inbox message matching `request` inside a single
    /// atomic `IMMEDIATE` transaction, routing accounts in `ArchiveMode::Server`
    /// (with a resolved server archive folder) to queued server moves and
    /// remaining accounts to local `message_archives`.
    pub(crate) fn archive_inbox_category_with_policy(
        &mut self,
        request: &crate::mail::ArchiveInboxCategoryRequest,
        mark_read: bool,
        policy: &crate::settings::ArchivePolicy,
        now: chrono::DateTime<Utc>,
        move_delay: chrono::Duration,
    ) -> Result<ArchiveChange, AppError> {
        let backends = self.account_backend_map()?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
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
            "SELECT m.id, m.account_id, m.mailbox_source_id, m.folder_id,
                    (SELECT archive_key FROM organization_keys WHERE message_id=m.id)
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             CROSS JOIN messages m INDEXED BY messages_by_folder ON m.folder_id = f.id
             WHERE f.selectable = 1 AND f.origin = 'remote' AND f.role = 'inbox' AND f.move_retention = 0
               AND m.account_id = f.account_id AND m.mailbox_source_id = f.mailbox_source_id
               AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions){guards}
               AND {cat_expr} = ?1
               AND (?2 IS NULL OR m.account_id IN (SELECT value FROM json_each(?2))){extra}",
        );
        let matched: Vec<(String, String, String, String, String)> = {
            let mut stmt = tx.prepare(&sql)?;
            stmt.query_map(rusqlite::params_from_iter(values), |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        if matched.is_empty() {
            return Ok(ArchiveChange {
                processed_count: 0,
                skipped_ids: Vec::new(),
                touched_keys: BTreeSet::new(),
                entries: Vec::new(),
                move_batch_ids: Vec::new(),
                effects: ArchiveEffects::default(),
                wake_accounts: BTreeSet::new(),
            });
        }

        let mut target_cache: HashMap<String, Option<String>> = HashMap::new();
        let mut server_moves: std::collections::BTreeMap<
            (String, String),
            Vec<(String, ArchiveKey)>,
        > = std::collections::BTreeMap::new();
        let mut local_keys: BTreeSet<ArchiveKey> = BTreeSet::new();
        for (msg_id, account_id, source_id, folder_id, key_str) in matched {
            let key = ArchiveKey {
                account_id: account_id.clone(),
                source_id,
                key: key_str,
            };
            let server_target =
                if policy.mode_for(&account_id) == crate::settings::ArchiveMode::Server {
                    if let Some(cached) = target_cache.get(&account_id) {
                        cached.clone()
                    } else {
                        let resolved = Storage::resolve_server_archive_folder_in(&tx, &account_id)?
                            .map(|(id, _)| id);
                        target_cache.insert(account_id.clone(), resolved.clone());
                        resolved
                    }
                } else {
                    None
                };
            if let Some(target_folder_id) = server_target
                && target_folder_id != folder_id
            {
                server_moves
                    .entry((account_id, target_folder_id))
                    .or_default()
                    .push((msg_id, key));
            } else {
                local_keys.insert(key);
            }
        }

        let mut combined = ArchiveChange {
            processed_count: 0,
            skipped_ids: Vec::new(),
            touched_keys: BTreeSet::new(),
            entries: Vec::new(),
            move_batch_ids: Vec::new(),
            effects: ArchiveEffects::default(),
            wake_accounts: BTreeSet::new(),
        };

        if !local_keys.is_empty() {
            let flag_backends = if mark_read { Some(&backends) } else { None };
            let processed = u32::try_from(local_keys.len()).unwrap_or(u32::MAX);
            let local_change = apply_archive_keys_in_tx(
                &tx,
                local_keys,
                processed,
                Vec::new(),
                true,
                flag_backends,
            )?;
            combined.processed_count = combined
                .processed_count
                .saturating_add(local_change.processed_count);
            combined.touched_keys.extend(local_change.touched_keys);
            combined.entries.extend(local_change.entries);
            combined.wake_accounts.extend(local_change.wake_accounts);
            combined.effects.changed_count = combined
                .effects
                .changed_count
                .saturating_add(local_change.effects.changed_count);
            for aid in local_change.effects.account_ids {
                if !combined.effects.account_ids.contains(&aid) {
                    combined.effects.account_ids.push(aid);
                }
            }
            for eid in local_change.effects.email_ids {
                if combined.effects.email_ids.len() < 500 {
                    combined.effects.email_ids.push(eid);
                }
            }
        }

        let flag_stamp = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        for ((account_id, target_folder_id), items) in server_moves {
            for chunk in items.chunks(MAX_ARCHIVE_BATCH) {
                let sub_ids: Vec<String> = chunk.iter().map(|(id, _)| id.clone()).collect();
                if mark_read {
                    for copy_id in &sub_ids {
                        if let Some((wake_acct, super::flag_changes::LocalChange::Queued)) =
                            super::flag_changes::mark_unread_message_in_tx(
                                &tx,
                                &backends,
                                copy_id,
                                &flag_stamp,
                            )?
                        {
                            combined.wake_accounts.insert(wake_acct);
                        }
                    }
                }
                let scheduled = match super::moves::schedule_move_in_tx(
                    &tx,
                    &backends,
                    &sub_ids,
                    &target_folder_id,
                    super::moves::MoveMode::Partial,
                    now,
                    move_delay,
                ) {
                    Ok(scheduled) => scheduled,
                    Err(error) if error.code == ErrorCode::NotFound => continue,
                    Err(error) => return Err(error),
                };
                let skipped: HashSet<&str> =
                    scheduled.skipped_ids.iter().map(String::as_str).collect();
                let mut moved_ids = Vec::with_capacity(chunk.len());
                for (id, key) in chunk {
                    if !skipped.contains(id.as_str()) {
                        moved_ids.push(id.clone());
                        combined.touched_keys.insert(key.clone());
                    }
                }
                if !scheduled.immediate {
                    combined.move_batch_ids.push(scheduled.batch_id);
                    combined.wake_accounts.insert(account_id.clone());
                }
                let count = u32::try_from(moved_ids.len()).unwrap_or(u32::MAX);
                combined.processed_count = combined.processed_count.saturating_add(count);
                combined.effects.changed_count =
                    combined.effects.changed_count.saturating_add(count);
                if count > 0 && !combined.effects.account_ids.contains(&account_id) {
                    combined.effects.account_ids.push(account_id.clone());
                }
                for eid in moved_ids {
                    if combined.effects.email_ids.len() < 500 {
                        combined.effects.email_ids.push(eid);
                    }
                }
            }
        }

        tx.commit()?;
        Ok(combined)
    }

    /// Archives up to `limit` visible unarchived inbox messages matching any
    /// `(account_id, lower_sender)` target in a single short `IMMEDIATE`
    /// transaction, routing accounts in `ArchiveMode::Server` (with a resolved
    /// server archive folder) to queued server moves and remaining or skipped
    /// rows to local `message_archives`.
    pub(crate) fn archive_inbox_senders_chunk_with_policy(
        &mut self,
        targets: &[(String, String)],
        mark_read: bool,
        policy: &crate::settings::ArchivePolicy,
        now: chrono::DateTime<Utc>,
        move_delay: chrono::Duration,
        limit: usize,
    ) -> Result<(ArchiveChange, bool), AppError> {
        if targets.is_empty() {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let empty = || ArchiveChange {
            processed_count: 0,
            skipped_ids: Vec::new(),
            touched_keys: BTreeSet::new(),
            entries: Vec::new(),
            move_batch_ids: Vec::new(),
            effects: ArchiveEffects::default(),
            wake_accounts: BTreeSet::new(),
        };
        if limit == 0 {
            return Ok((empty(), false));
        }
        let backends = self.account_backend_map()?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let presence = super::messages::QueryTablePresence::load(&tx)?;
        let sql = archive_inbox_senders_chunk_sql(&presence);
        let mut matched: Vec<(String, String, String, String, String)> = Vec::new();
        let mut has_more = false;
        {
            let mut stmt = tx.prepare(&sql)?;
            for (account_id, sender_address) in targets {
                let remaining = limit.saturating_sub(matched.len());
                if remaining == 0 {
                    has_more = true;
                    break;
                }
                let lower = sender_address.trim().to_ascii_lowercase();
                if lower.is_empty() {
                    continue;
                }
                // Request `remaining + 1` rows so we know whether another chunk
                // is needed without an extra round-trip when exactly `limit` remain.
                let fetch_limit = i64::try_from(remaining.saturating_add(1)).unwrap_or(i64::MAX);
                let mut seen_this_target = 0usize;
                let rows = stmt.query_map(params![lower, account_id, fetch_limit], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })?;
                for row in rows {
                    seen_this_target = seen_this_target.saturating_add(1);
                    let item = row?;
                    if matched.len() >= limit {
                        has_more = true;
                        break;
                    }
                    matched.push(item);
                }
                if seen_this_target > remaining {
                    has_more = true;
                    break;
                }
            }
        }
        if matched.is_empty() {
            tx.commit()?;
            return Ok((empty(), false));
        }

        let mut target_cache: HashMap<String, Option<String>> = HashMap::new();
        let mut server_moves: std::collections::BTreeMap<
            (String, String),
            Vec<(String, ArchiveKey)>,
        > = std::collections::BTreeMap::new();
        let mut local_keys: BTreeSet<ArchiveKey> = BTreeSet::new();
        for (msg_id, account_id, source_id, folder_id, key_str) in matched {
            let key = ArchiveKey {
                account_id: account_id.clone(),
                source_id,
                key: key_str,
            };
            let server_target =
                if policy.mode_for(&account_id) == crate::settings::ArchiveMode::Server {
                    if let Some(cached) = target_cache.get(&account_id) {
                        cached.clone()
                    } else {
                        let resolved = Storage::resolve_server_archive_folder_in(&tx, &account_id)?
                            .map(|(id, _)| id);
                        target_cache.insert(account_id.clone(), resolved.clone());
                        resolved
                    }
                } else {
                    None
                };
            if let Some(target_folder_id) = server_target
                && target_folder_id != folder_id
            {
                server_moves
                    .entry((account_id, target_folder_id))
                    .or_default()
                    .push((msg_id, key));
            } else {
                local_keys.insert(key);
            }
        }

        let mut combined = empty();
        let flag_stamp = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        for ((account_id, target_folder_id), items) in server_moves {
            let sub_ids: Vec<String> = items.iter().map(|(id, _)| id.clone()).collect();
            let scheduled = match super::moves::schedule_move_in_tx(
                &tx,
                &backends,
                &sub_ids,
                &target_folder_id,
                super::moves::MoveMode::Partial,
                now,
                move_delay,
            ) {
                Ok(scheduled) => scheduled,
                Err(error) if error.code == ErrorCode::NotFound => {
                    for (_, key) in items {
                        local_keys.insert(key);
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            let skipped: HashSet<&str> = scheduled.skipped_ids.iter().map(String::as_str).collect();
            let mut moved_ids = Vec::with_capacity(items.len());
            for (id, key) in items {
                if skipped.contains(id.as_str()) {
                    local_keys.insert(key);
                } else {
                    moved_ids.push(id);
                    combined.touched_keys.insert(key);
                }
            }
            if mark_read {
                for copy_id in &moved_ids {
                    if let Some((wake_acct, super::flag_changes::LocalChange::Queued)) =
                        super::flag_changes::mark_unread_message_in_tx(
                            &tx,
                            &backends,
                            copy_id,
                            &flag_stamp,
                        )?
                    {
                        combined.wake_accounts.insert(wake_acct);
                    }
                }
            }
            if !scheduled.immediate && !moved_ids.is_empty() {
                combined.move_batch_ids.push(scheduled.batch_id);
                combined.wake_accounts.insert(account_id.clone());
            }
            let count = u32::try_from(moved_ids.len()).unwrap_or(u32::MAX);
            combined.processed_count = combined.processed_count.saturating_add(count);
            combined.effects.changed_count = combined.effects.changed_count.saturating_add(count);
            if count > 0 && !combined.effects.account_ids.contains(&account_id) {
                combined.effects.account_ids.push(account_id);
            }
            for eid in moved_ids {
                if combined.effects.email_ids.len() < 500 {
                    combined.effects.email_ids.push(eid);
                }
            }
        }

        if !local_keys.is_empty() {
            let flag_backends = if mark_read { Some(&backends) } else { None };
            let local_processed = u32::try_from(local_keys.len()).unwrap_or(u32::MAX);
            let local_change = apply_archive_keys_in_tx(
                &tx,
                local_keys,
                local_processed,
                Vec::new(),
                true,
                flag_backends,
            )?;
            combined.processed_count = combined
                .processed_count
                .saturating_add(local_change.processed_count);
            combined.touched_keys.extend(local_change.touched_keys);
            combined.entries.extend(local_change.entries);
            combined.wake_accounts.extend(local_change.wake_accounts);
            combined.effects.changed_count = combined
                .effects
                .changed_count
                .saturating_add(local_change.effects.changed_count);
            for aid in local_change.effects.account_ids {
                if !combined.effects.account_ids.contains(&aid) {
                    combined.effects.account_ids.push(aid);
                }
            }
            for eid in local_change.effects.email_ids {
                if combined.effects.email_ids.len() < 500 {
                    combined.effects.email_ids.push(eid);
                }
            }
        }

        tx.commit()?;
        Ok((combined, has_more))
    }

    /// Atomically verifies every queued move batch is still unstarted, cancels
    /// them, and restores any local archive entries from the same receipt in a
    /// single `IMMEDIATE` transaction.
    pub(crate) fn restore_archive_with_moves(
        &mut self,
        entries: &[ArchiveEntry],
        move_batch_ids: &[String],
    ) -> Result<(ArchiveEffects, BTreeSet<String>), AppError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut effects = ArchiveEffects::default();
        let mut wake_accounts = BTreeSet::new();
        for batch_id in move_batch_ids {
            let (account_id, restored_ids) =
                super::moves::cancel_move_in_tx(&tx, batch_id, |_| true)?;
            wake_accounts.insert(account_id.clone());
            if !effects.account_ids.contains(&account_id) {
                effects.account_ids.push(account_id);
            }
            effects.changed_count = effects
                .changed_count
                .saturating_add(u32::try_from(restored_ids.len()).unwrap_or(u32::MAX));
            for id in restored_ids {
                if effects.email_ids.len() < 500 {
                    effects.email_ids.push(id);
                }
            }
        }
        if !entries.is_empty() {
            let local_effects = restore_archive_in_tx(&tx, entries)?;
            effects.changed_count = effects
                .changed_count
                .saturating_add(local_effects.changed_count);
            for aid in local_effects.account_ids {
                if !effects.account_ids.contains(&aid) {
                    effects.account_ids.push(aid);
                }
            }
            for eid in local_effects.email_ids {
                if effects.email_ids.len() < 500 {
                    effects.email_ids.push(eid);
                }
            }
        }
        tx.commit()?;
        Ok((effects, wake_accounts))
    }

    /// Moves up to `MAX_ARCHIVE_BATCH` visible locally-archived `INBOX` messages
    /// on eligible `ArchiveMode::Server` accounts into each account's server
    /// archive folder (with immediate write-back) in one atomic transaction.
    ///
    /// Legacy `message_archives` rows stay intact until `settlement::finish_landing`
    /// confirms each move so a failed or returned move never loses local archive
    /// state; pending moves already hide the local archive badge and count.
    pub(crate) fn migrate_local_archives(
        &mut self,
        account_ids: Option<&[String]>,
        policy: &crate::settings::ArchivePolicy,
        now: chrono::DateTime<Utc>,
    ) -> Result<
        (
            crate::mail::MigrateLocalArchivesOutcome,
            ArchiveEffects,
            BTreeSet<ArchiveKey>,
            BTreeSet<String>,
        ),
        AppError,
    > {
        let backends = self.account_backend_map()?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let candidate_accounts: Vec<(String, String)> = if let Some(ids) = account_ids {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            for aid in ids {
                if !seen.insert(aid.as_str()) {
                    continue;
                }
                let source_id: Option<String> = tx
                    .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
                    .query_row([aid], |r| r.get(0))
                    .optional()?;
                let Some(source_id) = source_id else {
                    if ids.len() == 1 {
                        return Err(AppError::new(ErrorCode::NotFound));
                    }
                    continue;
                };
                out.push((aid.clone(), source_id));
            }
            out
        } else {
            let mut stmt =
                tx.prepare_cached("SELECT id, mailbox_source_id FROM accounts ORDER BY id")?;
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut eligible: Vec<(String, String, String, String)> = Vec::new();
        for (aid, source_id) in candidate_accounts {
            if policy.mode_for(&aid) != crate::settings::ArchiveMode::Server {
                continue;
            }
            let Some((target_folder_id, _)) = Storage::resolve_server_archive_folder_in(&tx, &aid)?
            else {
                continue;
            };
            let Some(inbox_folder_id) = Storage::resolve_remote_inbox_folder_in(&tx, &aid)? else {
                continue;
            };
            if inbox_folder_id == target_folder_id {
                continue;
            }
            eligible.push((aid, source_id, inbox_folder_id, target_folder_id));
        }
        if eligible.is_empty() {
            return Ok((
                crate::mail::MigrateLocalArchivesOutcome {
                    moved_count: 0,
                    remaining_count: 0,
                },
                ArchiveEffects::default(),
                BTreeSet::new(),
                BTreeSet::new(),
            ));
        }

        let presence = super::messages::QueryTablePresence::load(&tx)?;
        if !presence.has_archives {
            return Ok((
                crate::mail::MigrateLocalArchivesOutcome {
                    moved_count: 0,
                    remaining_count: 0,
                },
                ArchiveEffects::default(),
                BTreeSet::new(),
                BTreeSet::new(),
            ));
        }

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
        let archived_pred = "EXISTS (SELECT 1 FROM message_archives ma
             WHERE ma.account_id = m.account_id AND ma.mailbox_source_id = m.mailbox_source_id
               AND ma.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id = m.id))";
        let page_sql = format!(
            "SELECT m.id, (SELECT archive_key FROM organization_keys WHERE message_id = m.id)
             FROM messages m INDEXED BY messages_by_folder
             WHERE m.folder_id = ?1
               AND m.account_id = ?2
               AND m.mailbox_source_id = ?3
               AND m.remote_state = 'present'
               AND m.id NOT IN (SELECT message_id FROM message_move_resolutions){guards}
               AND {archived_pred}
             ORDER BY m.received_at DESC, m.id DESC
             LIMIT ?4"
        );
        let count_sql = format!(
            "SELECT COUNT(*)
             FROM messages m INDEXED BY messages_by_folder
             WHERE m.folder_id = ?1
               AND m.account_id = ?2
               AND m.mailbox_source_id = ?3
               AND m.remote_state = 'present'
               AND m.id NOT IN (SELECT message_id FROM message_move_resolutions){guards}
               AND {archived_pred}"
        );

        type MigrationBatch = (String, String, Vec<(String, ArchiveKey)>);
        let mut budget = MAX_ARCHIVE_BATCH;
        let mut to_move: Vec<MigrationBatch> = Vec::new();
        let mut remaining_count: u32 = 0;
        for (aid, source_id, inbox_folder_id, target_folder_id) in eligible {
            if budget == 0 {
                let total: i64 = tx
                    .prepare_cached(&count_sql)?
                    .query_row(params![&inbox_folder_id, &aid, &source_id], |r| r.get(0))?;
                remaining_count =
                    remaining_count.saturating_add(u32::try_from(total.max(0)).unwrap_or(u32::MAX));
                continue;
            }
            let probe_limit = i64::try_from(budget + 1).unwrap_or(i64::MAX);
            let mut rows: Vec<(String, String)> = {
                let mut stmt = tx.prepare_cached(&page_sql)?;
                stmt.query_map(
                    params![&inbox_folder_id, &aid, &source_id, probe_limit],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?
            };
            if rows.is_empty() {
                continue;
            }
            let has_overflow = rows.len() > budget;
            if has_overflow {
                rows.truncate(budget);
                let total: i64 = tx
                    .prepare_cached(&count_sql)?
                    .query_row(params![&inbox_folder_id, &aid, &source_id], |r| r.get(0))?;
                let overflow = usize::try_from(total.max(0))
                    .unwrap_or(usize::MAX)
                    .saturating_sub(rows.len());
                remaining_count =
                    remaining_count.saturating_add(u32::try_from(overflow).unwrap_or(u32::MAX));
            }
            budget = budget.saturating_sub(rows.len());
            let items = rows
                .into_iter()
                .map(|(msg_id, key)| {
                    (
                        msg_id,
                        ArchiveKey {
                            account_id: aid.clone(),
                            source_id: source_id.clone(),
                            key,
                        },
                    )
                })
                .collect();
            to_move.push((aid, target_folder_id, items));
        }

        let mut moved_count: u32 = 0;
        let mut effects = ArchiveEffects::default();
        let mut touched_keys = BTreeSet::new();
        let mut wake_accounts = BTreeSet::new();
        for (aid, target_folder_id, items) in to_move {
            let ids: Vec<String> = items.iter().map(|(id, _)| id.clone()).collect();
            let scheduled = match super::moves::schedule_move_in_tx(
                &tx,
                &backends,
                &ids,
                &target_folder_id,
                super::moves::MoveMode::Partial,
                now,
                chrono::Duration::zero(),
            ) {
                Ok(scheduled) => scheduled,
                Err(error) if error.code == ErrorCode::NotFound => continue,
                Err(error) => return Err(error),
            };
            let skipped: HashSet<&str> = scheduled.skipped_ids.iter().map(String::as_str).collect();
            let mut moved_ids = Vec::with_capacity(items.len());
            for (id, key) in items {
                if !skipped.contains(id.as_str()) {
                    moved_ids.push(id);
                    touched_keys.insert(key);
                }
            }
            if moved_ids.is_empty() {
                continue;
            }
            let count = u32::try_from(moved_ids.len()).unwrap_or(u32::MAX);
            moved_count = moved_count.saturating_add(count);
            effects.changed_count = effects.changed_count.saturating_add(count);
            if !scheduled.immediate {
                wake_accounts.insert(aid.clone());
            }
            if !effects.account_ids.contains(&aid) {
                effects.account_ids.push(aid);
            }
            for eid in moved_ids {
                if effects.email_ids.len() < 500 {
                    effects.email_ids.push(eid);
                }
            }
        }

        tx.commit()?;
        Ok((
            crate::mail::MigrateLocalArchivesOutcome {
                moved_count,
                remaining_count,
            },
            effects,
            touched_keys,
            wake_accounts,
        ))
    }
}

#[cfg(test)]
mod tests;
