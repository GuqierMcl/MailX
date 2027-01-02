//! Local-only mail tags and message-tag bindings.
//! Organization follows an exact delivery or a confirmed provider object.
//! A local Sent copy keeps its outbox key until reconciliation.
use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{SecondsFormat, Utc};
use rusqlite::{OptionalExtension, Transaction, params};
use uuid::Uuid;

use super::Storage;
use super::archives::ArchiveEffects;
use super::messages::{LOCAL_COPIES, VISIBLE_MESSAGES, blocked_sql};
use crate::error::{AppError, ErrorCode};
use crate::mail::{
    CreateMailTagRequest, EmailSummary, LOCAL_SENT_PREFIX, MAX_TAG_BATCH, MAX_TAG_NAME_CHARS,
    MailTag, SelectedEmail, SetEmailTagsOutcome, SetEmailTagsRequest, TAG_PRESET_COLORS,
    UpdateMailTagRequest,
};

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(crate) fn validate_tag_name(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_TAG_NAME_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return Err(AppError::validation("name"));
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn validate_tag_color(raw: &str) -> Result<String, AppError> {
    let normalized = raw.trim().to_ascii_lowercase();
    let bytes = normalized.as_bytes();
    if bytes.len() != 7
        || bytes[0] != b'#'
        || !bytes[1..]
            .iter()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(AppError::validation("color"));
    }
    Ok(normalized)
}

pub(crate) fn parse_canonical_uuid(raw: &str, field: &'static str) -> Result<String, AppError> {
    let parsed = Uuid::parse_str(raw).map_err(|_| AppError::validation(field))?;
    if parsed.hyphenated().to_string() != raw {
        return Err(AppError::validation(field));
    }
    Ok(raw.to_owned())
}

fn ensure_unique_name(
    tx: &Transaction<'_>,
    name: &str,
    except_id: Option<&str>,
) -> Result<(), AppError> {
    let target = name.to_lowercase();
    let mut stmt = tx.prepare_cached("SELECT id, name FROM mail_tags")?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows
        .into_iter()
        .any(|(id, existing)| except_id != Some(id.as_str()) && existing.to_lowercase() == target)
    {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    Ok(())
}

/// Inverse operations needed to undo a `set_email_tags` call for one email.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TagRestoreEntry {
    pub undo_version: String,
    pub email_id: String,
    /// Tags removed by the call that undo must add back.
    pub add_tag_ids: Vec<String>,
    /// Tags added by the call that undo must remove.
    pub remove_tag_ids: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct TagMutation {
    pub outcome: SetEmailTagsOutcome,
    pub effects: ArchiveEffects,
    pub restores: Vec<TagRestoreEntry>,
    /// Portable `(account_id, message_id, all_tags_removed)` entries for E2EE dirty tracking.
    pub e2ee_dirty: Vec<(String, String, bool)>,
}

fn resolve_message_tag_key(
    tx: &Transaction<'_>,
    email_id: &str,
) -> Result<Option<(String, String, String)>, AppError> {
    if let Some(outbox_id) = email_id.strip_prefix(LOCAL_SENT_PREFIX) {
        let sql = format!(
            "SELECT o.account_id, a.mailbox_source_id,
                    ('o:' || o.id)
             {LOCAL_COPIES} AND o.id = ?1"
        );
        return tx
            .prepare_cached(&sql)?
            .query_row([outbox_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()
            .map_err(AppError::from);
    }
    let sql = format!(
        "SELECT m.account_id, m.mailbox_source_id,
                (SELECT archive_key FROM organization_keys WHERE message_id=m.id)
         {VISIBLE_MESSAGES} AND m.id = ?1"
    );
    tx.prepare_cached(&sql)?
        .query_row([email_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()
        .map_err(AppError::from)
}

fn tag_counts_in(
    tx: &rusqlite::Connection,
    account_ids: Option<&[String]>,
) -> Result<HashMap<String, (u32, u32)>, AppError> {
    let mut counts: HashMap<String, (u32, u32)> = HashMap::new();
    let has_any_tags: bool = tx
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM message_tags)")?
        .query_row([], |row| row.get(0))?;
    if !has_any_tags {
        return Ok(counts);
    }
    let account_json = match account_ids {
        Some([]) => return Ok(counts),
        Some(ids) => {
            Some(serde_json::to_string(ids).map_err(|_| AppError::new(ErrorCode::Internal))?)
        }
        None => None,
    };
    let candidate_accounts: Vec<String> = match account_ids {
        Some(ids) => ids.to_vec(),
        None => {
            let mut stmt = tx.prepare_cached("SELECT id FROM accounts")?;
            stmt.query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        }
    };
    let mut overlapping_accounts = Vec::new();
    for aid in candidate_accounts {
        if super::folders::account_uses_overlapping_label_folders(tx, &aid)? {
            overlapping_accounts.push(aid);
        }
    }
    let overlapping_json = (!overlapping_accounts.is_empty())
        .then(|| {
            serde_json::to_string(&overlapping_accounts)
                .map_err(|_| AppError::new(ErrorCode::Internal))
        })
        .transpose()?;
    let account_filter = if account_json.is_some() {
        " AND mt.account_id IN (SELECT value FROM json_each(?1))"
    } else {
        ""
    };
    let mirror_f = super::folders::virtual_mirror_folder_sql!("f");
    let mirror_cf = super::folders::virtual_mirror_folder_sql!("cf");
    let all_mail_cf = super::folders::all_mail_folder_sql!("cf");
    let overlapping_clause = if overlapping_json.is_some() {
        let param = if account_json.is_some() { "?2" } else { "?1" };
        format!(
            " AND (m.account_id NOT IN (SELECT value FROM json_each({param})) OR (
                f.id = (
                    SELECT cf.id
                    FROM messages cm
                    JOIN accounts ca ON ca.id = cm.account_id AND ca.mailbox_source_id = cm.mailbox_source_id
                    JOIN folders cf ON cf.id = COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = cm.id), cm.folder_id)
                         AND cf.account_id = cm.account_id AND cf.mailbox_source_id = cm.mailbox_source_id
                    WHERE cm.account_id = m.account_id
                      AND cm.id IN (SELECT message_id FROM organization_objects WHERE account_id=mt.account_id AND mailbox_source_id=mt.mailbox_source_id AND kind='gmail_message_id' AND value=substr(mt.archive_key,20))
                      AND cm.remote_state = 'present' AND cm.id NOT IN (SELECT message_id FROM message_move_resolutions)
                      AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = cm.id)
                      AND cf.selectable = 1
                      AND cf.role NOT IN ('junk', 'trash')
                      AND NOT {mirror_cf}
                    ORDER BY CASE
                        WHEN cf.role = 'inbox' THEN 0
                        WHEN cf.role = 'sent' THEN 3
                        WHEN {all_mail_cf} THEN 2
                        ELSE 1
                    END, cf.id
                    LIMIT 1
                )
            ))"
        )
    } else {
        String::new()
    };
    let msg_sql = format!(
        "SELECT tag_id, COUNT(*), SUM(unread_flag) FROM (
            SELECT mt.tag_id AS tag_id, CASE WHEN m.is_read = 0 THEN 1 ELSE 0 END AS unread_flag
            FROM message_tags mt
            CROSS JOIN organization_objects obj ON obj.account_id=mt.account_id
             AND obj.mailbox_source_id=mt.mailbox_source_id AND obj.kind='gmail_message_id'
             AND obj.value=substr(mt.archive_key,20)
         CROSS JOIN messages m ON m.id=obj.message_id
            JOIN accounts a
              ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
            JOIN folders f
              ON f.id = COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
             AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
            WHERE mt.archive_key GLOB 'p:gmail_message_id:*'
              {account_filter}
              AND m.mailbox_source_id = mt.mailbox_source_id
              AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
              AND f.selectable = 1
              AND f.role NOT IN ('junk', 'trash')
              AND NOT {mirror_f}
              AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
              AND NOT {blocked}
              {overlapping_clause}
            UNION ALL
            SELECT mt.tag_id AS tag_id, CASE WHEN m.is_read = 0 THEN 1 ELSE 0 END AS unread_flag
            FROM message_tags mt
            CROSS JOIN messages m
              ON m.id = substr(mt.archive_key, 3)
            JOIN accounts a
              ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
            JOIN folders f
              ON f.id = COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
             AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
            WHERE mt.archive_key GLOB 'i:*'
              {account_filter}
              AND m.account_id = mt.account_id
              AND m.mailbox_source_id = mt.mailbox_source_id
              AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
              AND f.selectable = 1
              AND f.role NOT IN ('junk', 'trash')
              AND NOT {mirror_f}
              AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
              AND NOT {blocked}
         ) GROUP BY tag_id",
        blocked = blocked_sql!(),
    );
    let mut stmt = tx.prepare_cached(&msg_sql)?;
    let map_row = |row: &rusqlite::Row<'_>| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
        ))
    };
    let rows = match (account_json.as_deref(), overlapping_json.as_deref()) {
        (Some(acc), Some(ov)) => stmt
            .query_map(params![acc, ov], map_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        (Some(acc), None) => stmt
            .query_map([acc], map_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        (None, Some(ov)) => stmt
            .query_map([ov], map_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        (None, None) => stmt
            .query_map([], map_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    };
    for (tag_id, total, unread) in rows {
        counts.insert(
            tag_id,
            (
                u32::try_from(total).unwrap_or(u32::MAX),
                u32::try_from(unread).unwrap_or(u32::MAX),
            ),
        );
    }

    let derived_local_sql = format!(
        "SELECT mt.tag_id, COUNT(*)
         FROM (
           SELECT o.account_id AS account_id,
                  a.mailbox_source_id AS mailbox_source_id,
                  ('o:' || o.id) AS archive_key
           {LOCAL_COPIES}
         ) lc
         JOIN message_tags mt
           ON mt.account_id = lc.account_id
          AND mt.mailbox_source_id = lc.mailbox_source_id
          AND mt.archive_key = lc.archive_key
         WHERE 1 = 1{account_filter}
         GROUP BY mt.tag_id"
    );
    let mut local_stmt = tx.prepare_cached(&derived_local_sql)?;
    let local_rows = if let Some(ref json) = account_json {
        local_stmt
            .query_map([json], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        local_stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (tag_id, local_total) in local_rows {
        let entry = counts.entry(tag_id).or_insert((0, 0));
        entry.0 = entry
            .0
            .saturating_add(u32::try_from(local_total).unwrap_or(u32::MAX));
    }
    Ok(counts)
}

fn list_tags_in(
    conn: &rusqlite::Connection,
    account_ids: Option<&[String]>,
) -> Result<Vec<MailTag>, AppError> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, name, color, sort_order, created_at, updated_at
         FROM mail_tags
         ORDER BY sort_order ASC, created_at ASC, id ASC",
    )?;
    let raw = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i32>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let counts = tag_counts_in(conn, account_ids)?;
    Ok(raw
        .into_iter()
        .map(|(id, name, color, sort_order, created_at, updated_at)| {
            let (total_count, unread_count) = counts.get(&id).copied().unwrap_or((0, 0));
            MailTag {
                id,
                name,
                color,
                sort_order,
                unread_count,
                total_count,
                created_at,
                updated_at,
            }
        })
        .collect())
}

impl Storage {
    pub(crate) fn list_mail_tags(&self) -> Result<Vec<MailTag>, AppError> {
        list_tags_in(&self.db, None)
    }

    pub(crate) fn list_mail_tags_for_accounts(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<MailTag>, AppError> {
        list_tags_in(&self.db, account_ids)
    }

    pub(crate) fn next_tag_preset_color(&self) -> Result<String, AppError> {
        let mut stmt = self
            .db
            .prepare_cached("SELECT color FROM mail_tags ORDER BY sort_order ASC, id ASC")?;
        let colors: Vec<String> = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let used: HashSet<&str> = colors.iter().map(String::as_str).collect();
        let chosen = TAG_PRESET_COLORS
            .iter()
            .copied()
            .find(|color| !used.contains(color))
            .unwrap_or(TAG_PRESET_COLORS[colors.len() % TAG_PRESET_COLORS.len()]);
        Ok(chosen.to_owned())
    }

    /// Finds a tag by exact canonical UUID or Unicode case-insensitive name.
    /// Note: this lightweight lookup returns `total_count: 0` and `unread_count: 0`;
    /// use [`Self::list_mail_tags`] when per-tag message counts are needed.
    pub(crate) fn find_mail_tag_by_id_or_name(
        &self,
        identifier: &str,
    ) -> Result<Option<MailTag>, AppError> {
        let trimmed = identifier.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let mut stmt = self.db.prepare_cached(
            "SELECT id, name, color, sort_order, created_at, updated_at
             FROM mail_tags
             ORDER BY sort_order ASC, created_at ASC, id ASC",
        )?;
        let rows: Vec<MailTag> = stmt
            .query_map([], |row| {
                Ok(MailTag {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    color: row.get(2)?,
                    sort_order: row.get(3)?,
                    total_count: 0,
                    unread_count: 0,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let found = if let Some(exact) = rows.iter().find(|tag| tag.id == trimmed) {
            Some(exact.clone())
        } else {
            let lowered = trimmed.to_lowercase();
            rows.into_iter()
                .find(|tag| tag.name.to_lowercase() == lowered)
        };
        Ok(found)
    }

    pub(crate) fn create_mail_tag(
        &mut self,
        request: &CreateMailTagRequest,
    ) -> Result<MailTag, AppError> {
        let name = validate_tag_name(&request.name)?;
        let color = validate_tag_color(&request.color)?;
        let tx = self.db.transaction()?;
        ensure_unique_name(&tx, &name, None)?;
        let next_order: i32 = tx.query_row(
            "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM mail_tags",
            [],
            |row| row.get(0),
        )?;
        let id = Uuid::new_v4().to_string();
        let timestamp = now();
        tx.execute(
            "INSERT INTO mail_tags (id, name, color, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, name, color, next_order, timestamp, timestamp],
        )?;
        tx.commit()?;
        Ok(MailTag {
            id,
            name,
            color,
            sort_order: next_order,
            unread_count: 0,
            total_count: 0,
            created_at: timestamp.clone(),
            updated_at: timestamp,
        })
    }

    /// Creates a new tag inside an existing transaction, or reuses an existing
    /// case-insensitive match if one already exists. Returns `(tag, created)`.
    pub(super) fn create_or_reuse_mail_tag_in_tx(
        tx: &Transaction<'_>,
        raw_name: &str,
    ) -> Result<(MailTag, bool), AppError> {
        let name = validate_tag_name(raw_name)?;
        let lowered = name.to_lowercase();
        let existing: Vec<MailTag> = {
            let mut stmt = tx.prepare_cached(
                "SELECT id, name, color, sort_order, created_at, updated_at
                 FROM mail_tags
                 ORDER BY sort_order ASC, created_at ASC, id ASC",
            )?;
            stmt.query_map([], |row| {
                Ok(MailTag {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    color: row.get(2)?,
                    sort_order: row.get(3)?,
                    unread_count: 0,
                    total_count: 0,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if let Some(found) = existing
            .iter()
            .find(|tag| tag.name.to_lowercase() == lowered)
        {
            return Ok((found.clone(), false));
        }
        let used: HashSet<&str> = existing.iter().map(|tag| tag.color.as_str()).collect();
        let color = TAG_PRESET_COLORS
            .iter()
            .copied()
            .find(|candidate| !used.contains(candidate))
            .unwrap_or(TAG_PRESET_COLORS[existing.len() % TAG_PRESET_COLORS.len()])
            .to_owned();
        let next_order: i32 = tx.query_row(
            "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM mail_tags",
            [],
            |row| row.get(0),
        )?;
        let id = Uuid::new_v4().to_string();
        let timestamp = now();
        tx.execute(
            "INSERT INTO mail_tags (id, name, color, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, name, color, next_order, timestamp, timestamp],
        )?;
        Ok((
            MailTag {
                id,
                name,
                color,
                sort_order: next_order,
                unread_count: 0,
                total_count: 0,
                created_at: timestamp.clone(),
                updated_at: timestamp,
            },
            true,
        ))
    }

    pub(crate) fn update_mail_tag(
        &mut self,
        request: &UpdateMailTagRequest,
    ) -> Result<MailTag, AppError> {
        let id = parse_canonical_uuid(&request.id, "id")?;
        if request.name.is_none() && request.color.is_none() {
            return Err(AppError::validation("request"));
        }
        let new_name = request.name.as_deref().map(validate_tag_name).transpose()?;
        let new_color = request
            .color
            .as_deref()
            .map(validate_tag_color)
            .transpose()?;
        let tx = self.db.transaction()?;
        let current: Option<(String, String, i32, String)> = tx
            .query_row(
                "SELECT name, color, sort_order, created_at FROM mail_tags WHERE id = ?1",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((cur_name, cur_color, sort_order, created_at)) = current else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let final_name = new_name.unwrap_or(cur_name);
        let final_color = new_color.unwrap_or(cur_color);
        ensure_unique_name(&tx, &final_name, Some(&id))?;
        let updated_at = now();
        tx.execute(
            "UPDATE mail_tags SET name = ?1, color = ?2, updated_at = ?3 WHERE id = ?4",
            params![final_name, final_color, updated_at, id],
        )?;
        let counts = tag_counts_in(&tx, None)?;
        tx.commit()?;
        let (total_count, unread_count) = counts.get(&id).copied().unwrap_or((0, 0));
        Ok(MailTag {
            id,
            name: final_name,
            color: final_color,
            sort_order,
            unread_count,
            total_count,
            created_at,
            updated_at,
        })
    }

    pub(crate) fn delete_mail_tag(&mut self, id: &str) -> Result<(), AppError> {
        let id = parse_canonical_uuid(id, "id")?;
        let tx = self.db.transaction()?;
        let deleted = tx.execute("DELETE FROM mail_tags WHERE id = ?1", [&id])?;
        if deleted == 0 {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn reorder_mail_tags(
        &mut self,
        tag_ids: &[String],
    ) -> Result<Vec<MailTag>, AppError> {
        let mut seen = HashSet::with_capacity(tag_ids.len());
        let mut ordered = Vec::with_capacity(tag_ids.len());
        for raw in tag_ids {
            let id = parse_canonical_uuid(raw, "tagIds")?;
            if !seen.insert(id.clone()) {
                return Err(AppError::validation("tagIds"));
            }
            ordered.push(id);
        }
        let tx = self.db.transaction()?;
        let existing: Vec<String> = {
            let mut stmt = tx.prepare_cached(
                "SELECT id FROM mail_tags ORDER BY sort_order ASC, created_at ASC, id ASC",
            )?;
            stmt.query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let existing_set: HashSet<&str> = existing.iter().map(String::as_str).collect();
        for id in &ordered {
            if !existing_set.contains(id.as_str()) {
                return Err(AppError::new(ErrorCode::NotFound));
            }
        }
        for id in existing {
            if seen.insert(id.clone()) {
                ordered.push(id);
            }
        }
        let timestamp = now();
        for (index, id) in ordered.iter().enumerate() {
            let order = i32::try_from(index).unwrap_or(i32::MAX);
            tx.execute(
                "UPDATE mail_tags SET sort_order = ?1, updated_at = ?2 WHERE id = ?3 AND sort_order <> ?1",
                params![order, timestamp, id],
            )?;
        }
        let result = list_tags_in(&tx, None)?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn set_email_tags(
        &mut self,
        request: &SetEmailTagsRequest,
        partial: bool,
    ) -> Result<TagMutation, AppError> {
        if request.email_ids.is_empty() || request.email_ids.len() > MAX_TAG_BATCH {
            return Err(AppError::validation("emailIds"));
        }
        let mut add_ids = Vec::with_capacity(request.add_tag_ids.len());
        let mut add_seen = HashSet::new();
        for raw in &request.add_tag_ids {
            let id = parse_canonical_uuid(raw, "addTagIds")?;
            if add_seen.insert(id.clone()) {
                add_ids.push(id);
            }
        }
        let mut remove_ids = Vec::with_capacity(request.remove_tag_ids.len());
        let mut remove_seen = HashSet::new();
        for raw in &request.remove_tag_ids {
            let id = parse_canonical_uuid(raw, "removeTagIds")?;
            if add_seen.contains(&id) {
                return Err(AppError::validation("tagIds"));
            }
            if remove_seen.insert(id.clone()) {
                remove_ids.push(id);
            }
        }
        if add_ids.is_empty() && remove_ids.is_empty() {
            return Err(AppError::validation("tagIds"));
        }

        let mut unique_emails = Vec::with_capacity(request.email_ids.len());
        let mut email_seen = HashSet::new();
        for id in &request.email_ids {
            if email_seen.insert(id.clone()) {
                unique_emails.push(id.clone());
            }
        }

        let backend_map = self.account_backend_map()?;
        let tx = self.db.transaction()?;
        for tag_id in add_ids.iter().chain(remove_ids.iter()) {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM mail_tags WHERE id = ?1)",
                [tag_id],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(AppError::new(ErrorCode::NotFound));
            }
        }

        let timestamp = now();
        let mut processed_count = 0u32;
        let mut changed_count = 0u32;
        let mut skipped_ids = Vec::new();
        let mut account_ids = BTreeSet::new();
        let mut changed_email_ids = Vec::new();
        let mut restores = Vec::new();
        let mut e2ee_dirty = Vec::new();

        let version = super::flag_changes::next_operation(&tx)?;
        let mut edited = HashSet::new();
        for email_id in unique_emails {
            let Some((account_id, source_id, archive_key)) =
                resolve_message_tag_key(&tx, &email_id)?
            else {
                if partial {
                    skipped_ids.push(email_id);
                    continue;
                }
                return Err(AppError::new(ErrorCode::NotFound));
            };
            processed_count += 1;
            if !edited.insert((account_id.clone(), source_id.clone(), archive_key.clone())) {
                continue;
            }
            let portable =
                super::organization::portable_header(&tx, &account_id, &source_id, &archive_key)?;
            for tag in add_ids.iter().chain(&remove_ids) {
                let item = format!("tag:{tag}");
                if let Some(expected) = &request.undo_version {
                    super::organization::verify(
                        &tx,
                        &account_id,
                        &source_id,
                        &archive_key,
                        &item,
                        expected,
                    )?;
                }
                tx.prepare_cached("INSERT INTO organization_decisions(account_id,mailbox_source_id,archive_key,item,version,removed,local_only)
                    VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(account_id,mailbox_source_id,archive_key,item)
                    DO UPDATE SET version=excluded.version,removed=excluded.removed,local_only=excluded.local_only")?
                    .execute(params![account_id,source_id,archive_key,item,version,remove_seen.contains(tag),portable.is_none()])?;
            }
            let mut added_for_email = Vec::new();
            let mut removed_for_email = Vec::new();
            for tag_id in &add_ids {
                let inserted = tx.prepare_cached(
                    "INSERT OR IGNORE INTO message_tags (account_id, mailbox_source_id, archive_key, tag_id, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?
                .execute(params![account_id, source_id, archive_key, tag_id, timestamp])?;
                if inserted > 0 {
                    added_for_email.push(tag_id.clone());
                }
            }
            for tag_id in &remove_ids {
                let deleted = tx.prepare_cached(
                    "DELETE FROM message_tags
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3 AND tag_id = ?4",
                )?
                .execute(params![account_id, source_id, archive_key, tag_id])?;
                if deleted > 0 {
                    removed_for_email.push(tag_id.clone());
                }
            }
            if !added_for_email.is_empty() || !removed_for_email.is_empty() {
                changed_count += 1;
                if let Some(msg_id) = portable
                    && backend_map.get(&account_id).map(|b| b.backend)
                        != Some(crate::accounts::backend::MailBackend::Local)
                {
                    let remaining: i64 = tx
                        .prepare_cached(
                            "SELECT COUNT(*) FROM message_tags
                         WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
                        )?
                        .query_row(params![account_id, source_id, archive_key], |r| r.get(0))?;
                    e2ee_dirty.push((account_id.clone(), msg_id, remaining == 0));
                }
                account_ids.insert(account_id);
                if changed_email_ids.len() < MAX_TAG_BATCH {
                    changed_email_ids.push(email_id.clone());
                }
                restores.push(TagRestoreEntry {
                    undo_version: version.to_string(),
                    email_id,
                    add_tag_ids: removed_for_email,
                    remove_tag_ids: added_for_email,
                });
            }
        }
        tx.commit()?;
        Ok(TagMutation {
            outcome: SetEmailTagsOutcome {
                processed_count,
                changed_count,
                skipped_ids,
            },
            effects: ArchiveEffects {
                account_ids: account_ids.into_iter().collect(),
                email_ids: changed_email_ids,
                changed_count,
            },
            restores,
            e2ee_dirty,
        })
    }

    pub(crate) fn lookup_tags_for_ids(
        &self,
        normal_ids: &[String],
        local_outbox_ids: &[String],
    ) -> Result<HashMap<String, Vec<String>>, AppError> {
        if normal_ids.is_empty() && local_outbox_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let has_tags: bool = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM mail_tags)")?
            .query_row([], |row| row.get(0))?;
        if !has_tags {
            return Ok(HashMap::new());
        }
        let mut map: HashMap<String, Vec<String>> = HashMap::new();
        if !normal_ids.is_empty() {
            let json_ids = serde_json::to_string(normal_ids)
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
            let mut stmt = self.db.prepare_cached(
                "SELECT m.id, mt.tag_id
                 FROM messages m
                 JOIN message_tags mt
                   ON mt.account_id = m.account_id
                  AND mt.mailbox_source_id = m.mailbox_source_id
                  AND mt.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=m.id)
                 JOIN mail_tags t ON t.id = mt.tag_id
                 WHERE m.id IN (SELECT value FROM json_each(?1))
                 ORDER BY t.sort_order ASC, t.created_at ASC, t.id ASC",
            )?;
            let rows = stmt
                .query_map([json_ids], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (email_id, tag_id) in rows {
                map.entry(email_id).or_default().push(tag_id);
            }
        }
        if !local_outbox_ids.is_empty() {
            let json_ids = serde_json::to_string(local_outbox_ids)
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
            let mut stmt = self.db.prepare_cached(
                "SELECT 'local-sent:' || o.id, mt.tag_id
                 FROM outbox o
                 JOIN accounts a ON a.id = o.account_id
                 JOIN message_tags mt
                   ON mt.account_id = o.account_id
                  AND mt.mailbox_source_id = a.mailbox_source_id
                  AND mt.archive_key = ('o:' || o.id)
                 JOIN mail_tags t ON t.id = mt.tag_id
                 WHERE o.id IN (SELECT value FROM json_each(?1))
                 ORDER BY t.sort_order ASC, t.created_at ASC, t.id ASC",
            )?;
            let rows = stmt
                .query_map([json_ids], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (email_id, tag_id) in rows {
                map.entry(email_id).or_default().push(tag_id);
            }
        }
        Ok(map)
    }

    pub(crate) fn attach_tags(&self, items: &mut [EmailSummary]) -> Result<(), AppError> {
        if items.is_empty() {
            return Ok(());
        }
        let mut normal_ids = Vec::new();
        let mut local_outbox_ids = Vec::new();
        for item in items.iter() {
            if item.sender_group.is_some() || item.category_group.is_some() {
                continue;
            }
            if let Some(outbox_id) = item.id.strip_prefix(LOCAL_SENT_PREFIX) {
                local_outbox_ids.push(outbox_id.to_owned());
            } else {
                normal_ids.push(item.id.clone());
            }
        }
        let mut map = self.lookup_tags_for_ids(&normal_ids, &local_outbox_ids)?;
        if map.is_empty() {
            return Ok(());
        }
        for item in items {
            if let Some(tag_ids) = map.remove(&item.id) {
                item.tag_ids = tag_ids;
            }
        }
        Ok(())
    }

    pub(crate) fn attach_selected_tags(&self, items: &mut [SelectedEmail]) -> Result<(), AppError> {
        if items.is_empty() {
            return Ok(());
        }
        let mut normal_ids = Vec::new();
        let mut local_outbox_ids = Vec::new();
        for item in items.iter() {
            if let Some(outbox_id) = item.id.strip_prefix(LOCAL_SENT_PREFIX) {
                local_outbox_ids.push(outbox_id.to_owned());
            } else {
                normal_ids.push(item.id.clone());
            }
        }
        let mut map = self.lookup_tags_for_ids(&normal_ids, &local_outbox_ids)?;
        if map.is_empty() {
            return Ok(());
        }
        for item in items {
            if let Some(tag_ids) = map.remove(&item.id) {
                item.tag_ids = tag_ids;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rusqlite::{Connection, params};
    use serde_json::json;
    use tempfile::TempDir;
    use uuid::Uuid;

    use crate::{
        SenderRuleState,
        accounts::{AccountService, sync_plan::tests::config},
        error::ErrorCode,
        imap::FolderStatus,
        mail::{
            ArchiveScope, CreateMailTagRequest, EmailListQuery, FolderRole, MarkReadScope,
            SetEmailTagsRequest, SnoozeScope, UpdateMailTagRequest,
        },
        secrets::test_support::MemorySecrets,
        storage::messages::SyncTarget,
        sync::{folders::FolderRecord, headers::MessageRecord},
    };

    struct Fixture {
        service: AccountService,
        db: Connection,
        account_id: String,
        mailbox_source_id: String,
        inbox: SyncTarget,
        sent: SyncTarget,
        trash: SyncTarget,
        junk: SyncTarget,
        _directory: TempDir,
    }

    fn folder(name: &str, role: FolderRole) -> FolderRecord {
        FolderRecord {
            remote_name: name.into(),
            parent_remote_name: None,
            name: name.into(),
            delimiter: Some("/".into()),
            role,
            selectable: true,
            attributes: vec![],
            status: Some(FolderStatus {
                messages: 10,
                unseen: 1,
                uid_next: Some(100),
                uid_validity: Some(10),
                highest_modseq: None,
            }),
        }
    }

    fn record(uid: u32, message_id: Option<&str>, from: &str, is_read: bool) -> MessageRecord {
        MessageRecord {
            uid,
            message_id_header: message_id.map(str::to_owned),
            original_message_id: None,
            provider_identity: None,
            sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
            in_reply_to: None,
            references_header: None,
            subject: format!("Subject {uid}"),
            from_name: None,
            from_address: from.into(),
            to_addresses: vec![],
            cc_addresses: vec![],
            reply_to_addresses: vec![],
            received_at: format!("2026-10-18T09:00:{uid:02}.000Z"),
            sent_at: None,
            size: Some(400),
            is_read,
            is_flagged: false,
            flags: vec![],
            has_attachment: false,
            detected_category: crate::mail::MailCategory::personal(),
            is_code_candidate: false,
            list_unsubscribe: None,
            list_unsubscribe_post: None,
        }
    }

    fn setup() -> Fixture {
        let directory = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let mut service = AccountService::open(directory.path(), secrets).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": Uuid::new_v4().to_string(),
                    "config": config(json!({ "kind": "direct" })),
                }))
                .unwrap(),
            )
            .unwrap();
        service
            .store_folders(
                &account.id,
                &account.mailbox_source_id,
                &[
                    folder("INBOX", FolderRole::Inbox),
                    folder("Sent", FolderRole::Sent),
                    folder("Trash", FolderRole::Trash),
                    folder("Junk", FolderRole::Junk),
                ],
            )
            .unwrap();
        let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        let target = |name: &str| {
            let folder_id: String = db
                .query_row(
                    "SELECT id FROM folders WHERE remote_name = ?1",
                    [name],
                    |row| row.get(0),
                )
                .unwrap();
            SyncTarget {
                account_id: account.id.clone(),
                mailbox_source_id: account.mailbox_source_id.clone(),
                folder_id,
                uid_validity: 10,
            }
        };
        let inbox = target("INBOX");
        let sent = target("Sent");
        let trash = target("Trash");
        let junk = target("Junk");
        for t in [&inbox, &sent, &trash, &junk] {
            service.ensure_generation(t, "2026-09-18").unwrap().unwrap();
        }
        Fixture {
            service,
            db,
            account_id: account.id,
            mailbox_source_id: account.mailbox_source_id,
            inbox,
            sent,
            trash,
            junk,
            _directory: directory,
        }
    }

    fn email_id_by_uid(db: &Connection, folder_id: &str, uid: u32) -> String {
        db.query_row(
            "SELECT id FROM messages WHERE folder_id = ?1 AND uid = ?2",
            params![folder_id, uid],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn tag_crud_validation_unicode_conflict_and_reorder() {
        let mut f = setup();
        assert!(f.service.list_mail_tags().unwrap().is_empty());

        let first = f
            .service
            .create_mail_tag(&CreateMailTagRequest {
                name: "  待回复  ".into(),
                color: "#D97706".into(),
            })
            .unwrap();
        assert_eq!(first.name, "待回复");
        assert_eq!(first.color, "#d97706");
        assert_eq!(first.sort_order, 0);

        // Unicode / ASCII case-insensitive uniqueness returns Conflict.
        let second = f
            .service
            .create_mail_tag(&CreateMailTagRequest {
                name: "Finance".into(),
                color: "#2563eb".into(),
            })
            .unwrap();
        let dup = f
            .service
            .create_mail_tag(&CreateMailTagRequest {
                name: "fInAnCe".into(),
                color: "#16a34a".into(),
            })
            .unwrap_err();
        assert_eq!(dup.code, ErrorCode::Conflict);

        // Invalid color or empty name returns Validation.
        assert_eq!(
            f.service
                .create_mail_tag(&CreateMailTagRequest {
                    name: "BadColor".into(),
                    color: "blue".into(),
                })
                .unwrap_err()
                .code,
            ErrorCode::Validation
        );
        assert_eq!(
            f.service
                .create_mail_tag(&CreateMailTagRequest {
                    name: "   ".into(),
                    color: "#2563eb".into(),
                })
                .unwrap_err()
                .code,
            ErrorCode::Validation
        );

        // Reorder and update.
        let reordered = f
            .service
            .reorder_mail_tags(&[second.id.clone(), first.id.clone()])
            .unwrap();
        assert_eq!(reordered[0].id, second.id);
        assert_eq!(reordered[0].sort_order, 0);
        assert_eq!(reordered[1].id, first.id);
        assert_eq!(reordered[1].sort_order, 1);

        let updated = f
            .service
            .update_mail_tag(&UpdateMailTagRequest {
                id: first.id.clone(),
                name: Some("紧急待复".into()),
                color: Some("#DC2626".into()),
            })
            .unwrap();
        assert_eq!(updated.name, "紧急待复");
        assert_eq!(updated.color, "#dc2626");

        f.service.delete_mail_tag(&first.id).unwrap();
        let remaining = f.service.list_mail_tags().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, second.id);
    }

    #[test]
    fn tags_follow_archive_and_sent_receipts_but_not_a_header_after_reset() {
        let mut f = setup();
        f.service
            .store_message_batch(
                &f.inbox,
                &[record(
                    1,
                    Some("keep-me@example.test"),
                    "alice@example.test",
                    false,
                )],
                1,
            )
            .unwrap()
            .unwrap();
        let inbox_msg_id = email_id_by_uid(&f.db, &f.inbox.folder_id, 1);
        let tag = f
            .service
            .create_mail_tag(&CreateMailTagRequest {
                name: "项目A".into(),
                color: "#2563eb".into(),
            })
            .unwrap();

        let outcome = f
            .service
            .set_email_tags(
                &SetEmailTagsRequest {
                    undo_version: None,
                    email_ids: vec![inbox_msg_id.clone()],
                    add_tag_ids: vec![tag.id.clone()],
                    remove_tag_ids: vec![],
                },
                false,
            )
            .unwrap()
            .outcome;
        assert_eq!(outcome.changed_count, 1);

        // Archiving locally preserves the tag and Tag View still lists it.
        f.service
            .archive_messages(std::slice::from_ref(&inbox_msg_id))
            .unwrap();
        let tagged = f
            .service
            .list_emails(&EmailListQuery {
                tag_id: Some(tag.id.clone()),
                archive: Some(ArchiveScope::Include),
                snooze: Some(SnoozeScope::Include),
                exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(tagged.items.len(), 1);
        assert_eq!(tagged.items[0].id, inbox_msg_id);
        assert_eq!(tagged.items[0].tag_ids, vec![tag.id.clone()]);

        // UIDVALIDITY reset creates a brand-new message row with the same Message-ID; tag survives.
        let reset_inbox = SyncTarget {
            uid_validity: 20,
            ..f.inbox.clone()
        };
        f.service
            .ensure_generation(&reset_inbox, "2026-09-18")
            .unwrap()
            .unwrap();
        f.service
            .store_message_batch(
                &reset_inbox,
                &[record(
                    55,
                    Some("keep-me@example.test"),
                    "alice@example.test",
                    false,
                )],
                55,
            )
            .unwrap()
            .unwrap();
        let after_reset = f
            .service
            .list_emails(&EmailListQuery {
                tag_id: Some(tag.id.clone()),
                archive: Some(ArchiveScope::Include),
                snooze: Some(SnoozeScope::Include),
                exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
                ..Default::default()
            })
            .unwrap();
        assert!(after_reset.items.is_empty());

        // Tag a local-sent outbox item and verify reconcile_sent_copies migrates its tag
        // even when the server rewrote Message-ID and preserved X-MailX-Original-Message-ID.
        let outbox_id = Uuid::new_v4().to_string();
        let mutation_id = Uuid::new_v4().to_string();
        let now = "2026-10-18T10:00:00.000Z";
        let envelope = json!({
            "from": "me@example.test",
            "to": ["bob@example.test"],
            "cc": [],
            "bcc": []
        })
        .to_string();
        f.db.execute(
            "INSERT INTO outbox(
                id, account_id, client_mutation_id, queue_canonical, message_id,
                snapshot_hash, snapshot_size, envelope, subject, recipients_preview,
                recipient_count, state, accepted_at, not_before, first_queued_at,
                created_at, updated_at, copy_status
             ) VALUES (
                ?1, ?2, ?3, '{}', '<orig-local@example.test>',
                'hhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhh', 128, ?5,
                'Local sent subject', '[\"bob@example.test\"]', 1, 'accepted', ?4, ?4, ?4,
                ?4, ?4, 'notNeeded'
             )",
            params![outbox_id, f.account_id, mutation_id, now, envelope],
        )
        .unwrap();
        let local_sent_id = format!("local-sent:{outbox_id}");
        f.service
            .set_email_tags(
                &SetEmailTagsRequest {
                    undo_version: None,
                    email_ids: vec![local_sent_id.clone()],
                    add_tag_ids: vec![tag.id.clone()],
                    remove_tag_ids: vec![],
                },
                false,
            )
            .unwrap();

        let mut rewritten_sent = record(
            77,
            Some("server-rewritten@qq.test"),
            "me@example.test",
            true,
        );
        rewritten_sent.original_message_id = Some("orig-local@example.test".into());
        f.service
            .store_message_batch(&f.sent, &[rewritten_sent], 77)
            .unwrap()
            .unwrap();
        f.service
            .reconcile_sent_folder(&f.account_id, &f.mailbox_source_id, &f.sent.folder_id)
            .unwrap();
        let sent_msg_id = email_id_by_uid(&f.db, &f.sent.folder_id, 77);
        let after_reconcile = f
            .service
            .list_emails(&EmailListQuery {
                tag_id: Some(tag.id.clone()),
                archive: Some(ArchiveScope::Include),
                snooze: Some(SnoozeScope::Include),
                exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
                ..Default::default()
            })
            .unwrap();
        assert!(
            after_reconcile
                .items
                .iter()
                .any(|item| item.id == sent_msg_id && item.tag_ids == vec![tag.id.clone()])
        );
    }

    #[test]
    fn tag_counts_exclude_junk_trash_blocked_and_mark_scope_read_marks_tag_emails() {
        let mut f = setup();
        f.service
            .store_message_batch(
                &f.inbox,
                &[
                    record(1, Some("m1@example.test"), "alice@example.test", false),
                    record(2, Some("m2@example.test"), "blocked@example.test", false),
                    record(3, Some("m3@example.test"), "bob@example.test", false),
                ],
                3,
            )
            .unwrap()
            .unwrap();
        f.service
            .store_message_batch(
                &f.trash,
                &[record(
                    4,
                    Some("m4@example.test"),
                    "alice@example.test",
                    false,
                )],
                4,
            )
            .unwrap()
            .unwrap();
        f.service
            .store_message_batch(
                &f.junk,
                &[record(
                    5,
                    Some("m5@example.test"),
                    "alice@example.test",
                    false,
                )],
                5,
            )
            .unwrap()
            .unwrap();
        f.service
            .set_sender_rule(
                "blocked@example.test",
                SenderRuleState {
                    is_blocked: true,
                    ..Default::default()
                },
            )
            .unwrap();

        let id1 = email_id_by_uid(&f.db, &f.inbox.folder_id, 1);
        let id2 = email_id_by_uid(&f.db, &f.inbox.folder_id, 2);
        let id3 = email_id_by_uid(&f.db, &f.inbox.folder_id, 3);
        let id_trash = email_id_by_uid(&f.db, &f.trash.folder_id, 4);
        let id_junk = email_id_by_uid(&f.db, &f.junk.folder_id, 5);

        let tag_a = f
            .service
            .create_mail_tag(&CreateMailTagRequest {
                name: "待处理".into(),
                color: "#2563eb".into(),
            })
            .unwrap();
        let tag_b = f
            .service
            .create_mail_tag(&CreateMailTagRequest {
                name: "跟进".into(),
                color: "#7c3aed".into(),
            })
            .unwrap();

        // Tag inbox normal (id1), blocked (id2), trash (id_trash), junk (id_junk).
        // Leave id3 untagged.
        f.service
            .set_email_tags(
                &SetEmailTagsRequest {
                    undo_version: None,
                    email_ids: vec![id1.clone(), id2, id_trash, id_junk],
                    add_tag_ids: vec![tag_b.id.clone(), tag_a.id.clone()],
                    remove_tag_ids: vec![],
                },
                false,
            )
            .unwrap();

        // Counts only include id1 (excluding blocked, trash, junk).
        let listed = f.service.list_mail_tags().unwrap();
        assert_eq!(listed[0].id, tag_a.id);
        assert_eq!(listed[0].total_count, 1);
        assert_eq!(listed[0].unread_count, 1);

        // `select_emails` returns `tag_ids` ordered by `sort_order` (tag_a before tag_b).
        let selected = f
            .service
            .select_emails(&EmailListQuery {
                tag_id: Some(tag_a.id.clone()),
                archive: Some(ArchiveScope::Include),
                snooze: Some(SnoozeScope::Include),
                exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(selected.items.len(), 1);
        assert_eq!(selected.items[0].id, id1);
        assert_eq!(
            selected.items[0].tag_ids,
            vec![tag_a.id.clone(), tag_b.id.clone()]
        );

        // Mark all read in tag_a marks id1 read and leaves untagged id3 unread.
        let marked = f
            .service
            .mark_scope_read(
                &MarkReadScope::Tag {
                    tag_id: tag_a.id.clone(),
                },
                None,
            )
            .unwrap();
        assert_eq!(marked.0, 1);
        let listed_after = f.service.list_mail_tags().unwrap();
        assert_eq!(listed_after[0].unread_count, 0);
        assert_eq!(listed_after[0].total_count, 1);
        // Multi-tag AND filter (`tag_ids`) returns only messages carrying EVERY requested tag.
        f.service
            .set_email_tags(
                &SetEmailTagsRequest {
                    undo_version: None,
                    email_ids: vec![id3.clone()],
                    add_tag_ids: vec![tag_a.id.clone()],
                    remove_tag_ids: vec![],
                },
                false,
            )
            .unwrap();
        let both_tags = f
            .service
            .list_emails(&EmailListQuery {
                tag_ids: vec![tag_a.id.clone(), tag_b.id.clone()],
                archive: Some(ArchiveScope::Include),
                snooze: Some(SnoozeScope::Include),
                exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(both_tags.items.len(), 1);
        assert_eq!(both_tags.items[0].id, id1);

        let untagged_detail = f.service.get_email(&id3).unwrap();
        assert!(!untagged_detail.summary.is_read);
    }
}
