//! Local mail category catalog, per-message manual overrides, lightweight
//! auto-classification rules, and E2EE sync persistence.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{SecondsFormat, Utc};
use rusqlite::{
    Connection, OptionalExtension, Transaction, params, params_from_iter, types::Value,
};
use uuid::Uuid;

use super::Storage;
use super::archives::ArchiveEffects;
use super::tags::parse_canonical_uuid;
use crate::error::{AppError, ErrorCode};
use crate::mail::{
    CategoryAutoRule, CategoryIcon, CreateMailCategoryRequest, ListMailCategoriesRequest,
    MAX_CATEGORY_AUTO_RULE_ACCOUNTS, MAX_CATEGORY_AUTO_RULE_ITEM_CHARS,
    MAX_CATEGORY_AUTO_RULE_ITEMS, MAX_CATEGORY_BATCH, MAX_CATEGORY_NAME_CHARS, MAX_MAIL_CATEGORIES,
    MailCategory, MailCategoryDef, NEWSLETTERS_CATEGORY_ID, NOTIFICATIONS_CATEGORY_ID,
    PERSONAL_CATEGORY_ID, PreviousEmailCategoryOverride, RestoreEmailsCategoryRequest,
    SetEmailsCategoryOutcome, SetEmailsCategoryRequest, UpdateMailCategoryRequest,
};

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(crate) fn validate_category_color(raw: &str, field: &'static str) -> Result<String, AppError> {
    let normalized = raw.trim().to_ascii_lowercase();
    let bytes = normalized.as_bytes();
    if bytes.len() != 7
        || bytes[0] != b'#'
        || !bytes[1..]
            .iter()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(AppError::validation(field));
    }
    Ok(normalized)
}

fn validate_custom_name(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_CATEGORY_NAME_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return Err(AppError::validation("name"));
    }
    Ok(trimmed.to_owned())
}

fn validate_builtin_name(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_CATEGORY_NAME_CHARS || trimmed.chars().any(char::is_control) {
        return Err(AppError::validation("name"));
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn validate_auto_rule(
    rule: &CategoryAutoRule,
) -> Result<Option<CategoryAutoRule>, AppError> {
    if rule.senders_and_domains.len() > MAX_CATEGORY_AUTO_RULE_ITEMS {
        return Err(AppError::validation("autoRule.sendersAndDomains"));
    }
    if rule.subject_keywords.len() > MAX_CATEGORY_AUTO_RULE_ITEMS {
        return Err(AppError::validation("autoRule.subjectKeywords"));
    }
    if rule.account_ids.len() > MAX_CATEGORY_AUTO_RULE_ACCOUNTS {
        return Err(AppError::validation("autoRule.accountIds"));
    }

    let mut senders_and_domains = Vec::new();
    let mut seen_senders = HashSet::new();
    for raw in &rule.senders_and_domains {
        let trimmed = raw.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().count() > MAX_CATEGORY_AUTO_RULE_ITEM_CHARS
            || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
            || trimmed == "@"
        {
            return Err(AppError::validation("autoRule.sendersAndDomains"));
        }
        // Normalize domain tokens (`@example.com` or `example.com`) vs exact address (`a@example.com`).
        let normalized = if let Some(domain) = trimmed.strip_prefix('@') {
            if domain.is_empty() || domain.contains('@') || !domain.contains('.') {
                return Err(AppError::validation("autoRule.sendersAndDomains"));
            }
            format!("@{domain}")
        } else if let Some((local, domain)) = trimmed.split_once('@') {
            if local.is_empty() || domain.is_empty() || domain.contains('@') {
                return Err(AppError::validation("autoRule.sendersAndDomains"));
            }
            trimmed
        } else {
            if !trimmed.contains('.') {
                return Err(AppError::validation("autoRule.sendersAndDomains"));
            }
            format!("@{trimmed}")
        };
        if seen_senders.insert(normalized.clone()) {
            senders_and_domains.push(normalized);
        }
    }

    let mut subject_keywords = Vec::new();
    let mut seen_kw = HashSet::new();
    for raw in &rule.subject_keywords {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().count() > MAX_CATEGORY_AUTO_RULE_ITEM_CHARS
            || trimmed.chars().any(char::is_control)
        {
            return Err(AppError::validation("autoRule.subjectKeywords"));
        }
        if seen_kw.insert(trimmed.to_lowercase()) {
            subject_keywords.push(trimmed.to_owned());
        }
    }

    let mut account_ids = Vec::new();
    let mut seen_acc = HashSet::new();
    for raw in &rule.account_ids {
        let id = parse_canonical_uuid(raw, "autoRule.accountIds")?;
        if seen_acc.insert(id.clone()) {
            account_ids.push(id);
        }
    }

    let cleaned = CategoryAutoRule {
        senders_and_domains,
        subject_keywords,
        account_ids,
    };
    if cleaned.is_empty() {
        Ok(None)
    } else {
        Ok(Some(cleaned))
    }
}

fn ensure_unique_category_name(
    conn: &Connection,
    name: &str,
    exclude_id: Option<&str>,
) -> Result<(), AppError> {
    if name.is_empty() {
        return Ok(());
    }
    let needle = name.to_lowercase();
    let mut stmt = conn.prepare_cached("SELECT id, name FROM mail_categories WHERE name <> ''")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    for (id, existing) in rows {
        if exclude_id.is_some_and(|ex| ex == id) {
            continue;
        }
        if existing.trim().to_lowercase() == needle {
            return Err(AppError::new(ErrorCode::Conflict));
        }
    }
    Ok(())
}

pub(crate) fn category_exists(conn: &Connection, id: &MailCategory) -> Result<bool, AppError> {
    Ok(conn
        .prepare_cached("SELECT EXISTS (SELECT 1 FROM mail_categories WHERE id = ?1)")?
        .query_row([id.as_str()], |r| r.get(0))?)
}

pub(crate) fn category_exists_and_enabled(
    conn: &Connection,
    id: &MailCategory,
) -> Result<bool, AppError> {
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM mail_categories WHERE id = ?1 AND enabled = 1)",
        )?
        .query_row([id.as_str()], |r| r.get(0))?)
}

#[derive(Clone, Debug)]
struct RawCategoryRow {
    id: String,
    is_builtin: bool,
    name: String,
    icon: CategoryIcon,
    color: String,
    sort_order: i32,
    enabled: bool,
    fold_in_focused: bool,
    mute_notifications: bool,
    auto_rule: Option<CategoryAutoRule>,
    created_at: String,
    updated_at: String,
}

fn load_raw_categories(conn: &Connection) -> Result<Vec<RawCategoryRow>, AppError> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, is_builtin, name, icon, color, sort_order, enabled,
                fold_in_focused, mute_notifications, auto_rule_json, created_at, updated_at
         FROM mail_categories
         ORDER BY sort_order ASC, created_at ASC, id ASC",
    )?;
    let rows = stmt
        .query_map([], |row| {
            let icon_str: String = row.get(3)?;
            let auto_rule_json: Option<String> = row.get(9)?;
            let auto_rule = auto_rule_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<CategoryAutoRule>(raw).ok())
                .filter(|r| !r.is_empty());
            Ok(RawCategoryRow {
                id: row.get(0)?,
                is_builtin: row.get::<_, i64>(1)? != 0,
                name: row.get(2)?,
                icon: CategoryIcon::from_db_str(&icon_str).unwrap_or(CategoryIcon::Folder),
                color: row.get(4)?,
                sort_order: row.get(5)?,
                enabled: row.get::<_, i64>(6)? != 0,
                fold_in_focused: row.get::<_, i64>(7)? != 0,
                mute_notifications: row.get::<_, i64>(8)? != 0,
                auto_rule,
                created_at: row.get(10)?,
                updated_at: row.get(11)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn category_inbox_counts(
    conn: &Connection,
    account_id: Option<&str>,
    account_ids: Option<&[String]>,
) -> Result<HashMap<String, (u32, u32)>, AppError> {
    if account_ids.is_some_and(|ids| ids.is_empty()) {
        return Ok(HashMap::new());
    }
    let inbox_folder_ids: Vec<String> = {
        let mut f_vals: Vec<Value> = Vec::new();
        let mut f_extra = String::new();
        if let Some(aid) = account_id {
            f_extra.push_str(" AND f.account_id = ?");
            f_vals.push(aid.to_owned().into());
        }
        if let Some(ids) = account_ids {
            let marks = vec!["?"; ids.len()].join(",");
            f_extra.push_str(&format!(" AND f.account_id IN ({marks})"));
            f_vals.extend(ids.iter().cloned().map(Value::from));
        }
        let f_sql = format!(
            "SELECT f.id FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             WHERE f.selectable = 1 AND f.role = 'inbox'{f_extra}"
        );
        let mut stmt = conn.prepare_cached(&f_sql)?;
        stmt.query_map(params_from_iter(f_vals), |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    if inbox_folder_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let presence = super::messages::QueryTablePresence::load(conn)?;
    let cat_expr = presence.cat.effective_category_sql("m");
    let vis_folder = presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
    let mut guards = String::new();
    if presence.has_moves {
        guards
            .push_str(" AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)");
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
        "SELECT {cat_expr} AS cat,
                COUNT(*) AS total_count,
                SUM(CASE WHEN m.is_read = 0 THEN 1 ELSE 0 END) AS unread_count
         {vis_folder}
           AND m.folder_id = ?1
           {guards}
         GROUP BY cat"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut map: HashMap<String, (u32, u32)> = HashMap::new();
    for folder_id in &inbox_folder_ids {
        let rows = stmt
            .query_map([folder_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    u32::try_from(row.get::<_, i64>(1)?).unwrap_or(u32::MAX),
                    u32::try_from(row.get::<_, i64>(2)?).unwrap_or(u32::MAX),
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (cat, total, unread) in rows {
            let entry = map.entry(cat).or_insert((0, 0));
            entry.0 = entry.0.saturating_add(unread);
            entry.1 = entry.1.saturating_add(total);
        }
    }
    Ok(map)
}

fn to_def(row: RawCategoryRow, counts: &HashMap<String, (u32, u32)>) -> MailCategoryDef {
    let (inbox_unread_count, inbox_total_count) = counts.get(&row.id).copied().unwrap_or((0, 0));
    MailCategoryDef {
        id: MailCategory(row.id),
        is_builtin: row.is_builtin,
        name: row.name,
        icon: row.icon,
        color: row.color,
        sort_order: row.sort_order,
        enabled: row.enabled,
        fold_in_focused: row.fold_in_focused,
        mute_notifications: row.mute_notifications,
        auto_rule: row.auto_rule,
        inbox_unread_count,
        inbox_total_count,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

/// Candidate message metadata for evaluating lightweight `CategoryAutoRule`s.
pub(crate) struct AutoRuleCandidate {
    pub account_id: String,
    pub mailbox_source_id: String,
    pub archive_key: String,
    pub from_address: String,
    pub subject: String,
    pub is_blocked: bool,
}

fn load_enabled_auto_rules(conn: &Connection) -> Result<Vec<(String, CategoryAutoRule)>, AppError> {
    Ok(load_raw_categories(conn)?
        .into_iter()
        .filter(|c| c.enabled && c.id != PERSONAL_CATEGORY_ID)
        .filter_map(|c| c.auto_rule.map(|rule| (c.id, rule)))
        .collect())
}

/// Evaluates all enabled categories' `CategoryAutoRule`s in `sort_order` order for
/// newly arrived inbox messages, inserting the first matching category into
/// `message_assigned_categories` (`source = 'auto'`).
pub(crate) fn apply_category_auto_rules_in_tx(
    tx: &Transaction<'_>,
    candidates: &[AutoRuleCandidate],
    timestamp: &str,
) -> Result<usize, AppError> {
    if candidates.is_empty() {
        return Ok(0);
    }
    let categories = load_enabled_auto_rules(tx)?;
    if categories.is_empty() {
        return Ok(0);
    }
    let mut upsert = tx.prepare_cached(
        "INSERT INTO message_assigned_categories(
             account_id, mailbox_source_id, archive_key, source, category_id, updated_at
         ) VALUES (?1, ?2, ?3, 'auto', ?4, ?5)
         ON CONFLICT(account_id, mailbox_source_id, archive_key, source)
         DO UPDATE SET category_id = excluded.category_id, updated_at = excluded.updated_at",
    )?;
    let mut applied = 0usize;
    for candidate in candidates {
        if candidate.is_blocked {
            continue;
        }
        if let Some((cat_id, _)) = categories.iter().find(|(_, rule)| {
            rule.matches(
                &candidate.account_id,
                &candidate.from_address,
                &candidate.subject,
            )
        }) {
            upsert.execute(params![
                candidate.account_id,
                candidate.mailbox_source_id,
                candidate.archive_key,
                cat_id,
                timestamp,
            ])?;
            applied += 1;
        }
    }
    Ok(applied)
}

/// Retroactively recalculates all `'auto'` assignments across currently visible
/// non-blocked inbox messages in `sort_order` precedence (first matching enabled
/// category wins, matching incremental `apply_category_auto_rules_in_tx`).
fn recompute_all_auto_assignments_in_tx(
    tx: &Transaction<'_>,
    timestamp: &str,
) -> Result<usize, AppError> {
    tx.execute(
        "DELETE FROM message_assigned_categories WHERE source = 'auto'",
        [],
    )?;
    let rules = load_enabled_auto_rules(tx)?;
    if rules.is_empty() {
        return Ok(0);
    }

    let inbox_folder_ids: Vec<String> = {
        let mut stmt = tx.prepare_cached(
            "SELECT f.id FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             WHERE f.selectable = 1 AND f.role = 'inbox'",
        )?;
        stmt.query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let presence = super::messages::QueryTablePresence::load(tx)?;
    let vis_folder = presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
    let blocked_guard = if presence.has_blocked_senders {
        format!(" AND NOT {}", presence.blocked_sql("m"))
    } else {
        String::new()
    };
    let sql = format!(
        "SELECT m.account_id, m.mailbox_source_id,
                (SELECT archive_key FROM organization_keys WHERE message_id=m.id) AS archive_key,
                m.from_address, m.subject
         {vis_folder}
           AND m.folder_id = ?1
           {blocked_guard}"
    );
    let matches: Vec<(String, String, String, String)> = {
        let mut stmt = tx.prepare_cached(&sql)?;
        let mut out = Vec::new();
        for folder_id in &inbox_folder_ids {
            let rows = stmt.query_map([folder_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?;
            for row in rows {
                let (account_id, source_id, archive_key, from_address, subject) = row?;
                if let Some((cat_id, _)) = rules
                    .iter()
                    .find(|(_, rule)| rule.matches(&account_id, &from_address, &subject))
                {
                    out.push((account_id, source_id, archive_key, cat_id.clone()));
                }
            }
        }
        out
    };
    if matches.is_empty() {
        return Ok(0);
    }
    let mut upsert = tx.prepare_cached(
        "INSERT INTO message_assigned_categories(
             account_id, mailbox_source_id, archive_key, source, category_id, updated_at
         ) VALUES (?1, ?2, ?3, 'auto', ?4, ?5)
         ON CONFLICT(account_id, mailbox_source_id, archive_key, source)
         DO UPDATE SET category_id = excluded.category_id, updated_at = excluded.updated_at",
    )?;
    for (account_id, source_id, archive_key, category_id) in &matches {
        upsert.execute(params![
            account_id,
            source_id,
            archive_key,
            category_id,
            timestamp
        ])?;
    }
    Ok(matches.len())
}

/// Clears stale per-message manual overrides for a sender inside the caller's
/// transaction when escalating to a sender-level category rule.
/// Deliberately preserves `'rule'` assignments (`mail_rules`) because mail rules
/// outrank sender rules and `mail_rule_applied` would not re-run them later.
pub(crate) fn clear_manual_overrides_for_sender_in_tx(
    tx: &Transaction<'_>,
    normalized_address: &str,
) -> Result<(), AppError> {
    if normalized_address.is_empty() {
        return Ok(());
    }
    tx.execute(
        "DELETE FROM message_category_overrides
         WHERE (account_id, mailbox_source_id, archive_key) IN (
             SELECT m.account_id, m.mailbox_source_id,
                    (SELECT archive_key FROM organization_keys WHERE message_id=m.id)
             FROM messages m
             WHERE lower(m.from_address) = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
         )",
        [normalized_address],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedMailCategoryPayload {
    pub id: String,
    pub is_builtin: bool,
    pub name: String,
    pub icon: CategoryIcon,
    pub color: String,
    pub sort_order: i32,
    pub enabled: bool,
    pub fold_in_focused: bool,
    pub mute_notifications: bool,
    #[serde(default)]
    pub auto_rule: Option<CategoryAutoRule>,
}

impl Storage {
    pub(crate) fn list_mail_categories(
        &self,
        request: &ListMailCategoriesRequest,
    ) -> Result<Vec<MailCategoryDef>, AppError> {
        let rows = load_raw_categories(&self.db)?;
        let counts = category_inbox_counts(
            &self.db,
            request.account_id.as_deref(),
            request.account_ids.as_deref(),
        )?;
        Ok(rows.into_iter().map(|r| to_def(r, &counts)).collect())
    }

    pub(crate) fn find_mail_category_by_id_or_name(
        &self,
        identifier: &str,
    ) -> Result<Option<MailCategoryDef>, AppError> {
        let trimmed = identifier.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let lower = trimmed.to_lowercase();
        let builtin_alias = match lower.as_str() {
            "personal" | "primary" | "个人" | "個人" | "主要" => Some(PERSONAL_CATEGORY_ID),
            "notifications" | "notification" | "通知" => Some(NOTIFICATIONS_CATEGORY_ID),
            "newsletters" | "newsletter" | "订阅" | "電子報" | "ニュースレター" => {
                Some(NEWSLETTERS_CATEGORY_ID)
            }
            _ => None,
        };
        let rows = load_raw_categories(&self.db)?;
        let matched = rows.into_iter().find(|r| {
            r.id == trimmed
                || r.id.eq_ignore_ascii_case(trimmed)
                || (!r.name.is_empty() && r.name.trim().to_lowercase() == lower)
                || builtin_alias.is_some_and(|alias| r.id == alias)
        });
        let Some(row) = matched else {
            return Ok(None);
        };
        // Avoid scanning the entire inbox when callers only need id/enabled metadata.
        let empty = HashMap::new();
        Ok(Some(to_def(row, &empty)))
    }

    pub(crate) fn create_mail_category(
        &mut self,
        request: &CreateMailCategoryRequest,
    ) -> Result<MailCategoryDef, AppError> {
        let name = validate_custom_name(&request.name)?;
        let color = validate_category_color(&request.color, "color")?;
        let auto_rule = match &request.auto_rule {
            Some(r) => validate_auto_rule(r)?,
            None => None,
        };
        let auto_rule_json = auto_rule
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let fold_in_focused = request.fold_in_focused.unwrap_or(true);
        let mute_notifications = request.mute_notifications.unwrap_or(false);
        let now = now_iso();
        let id = Uuid::new_v4().to_string();

        let tx = self.db.transaction()?;
        let total: i64 = tx.query_row("SELECT COUNT(*) FROM mail_categories", [], |r| r.get(0))?;
        if total as usize >= MAX_MAIL_CATEGORIES {
            return Err(AppError::validation("categories"));
        }
        ensure_unique_category_name(&tx, &name, None)?;
        let max_order: i32 = tx.query_row(
            "SELECT COALESCE(MAX(sort_order), 0) FROM mail_categories",
            [],
            |r| r.get(0),
        )?;
        let sort_order = max_order.saturating_add(10);

        tx.execute(
            "INSERT INTO mail_categories(
                 id, is_builtin, name, icon, color, sort_order, enabled,
                 fold_in_focused, mute_notifications, auto_rule_json, created_at, updated_at
             ) VALUES (?1, 0, ?2, ?3, ?4, ?5, 1, ?6, ?7, ?8, ?9, ?9)",
            params![
                id,
                name,
                request.icon.as_db_str(),
                color,
                sort_order,
                i64::from(fold_in_focused),
                i64::from(mute_notifications),
                auto_rule_json,
                now,
            ],
        )?;
        if request.apply_to_existing.unwrap_or(false) && auto_rule.is_some() {
            recompute_all_auto_assignments_in_tx(&tx, &now)?;
        }
        let counts = category_inbox_counts(&tx, None, None)?;
        let row = load_raw_categories(&tx)?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
        tx.commit()?;
        Ok(to_def(row, &counts))
    }

    pub(crate) fn update_mail_category(
        &mut self,
        request: &UpdateMailCategoryRequest,
    ) -> Result<MailCategoryDef, AppError> {
        let id = request.id.as_str();
        let now = now_iso();
        let tx = self.db.transaction()?;
        let existing = load_raw_categories(&tx)?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;

        let is_personal = existing.id == PERSONAL_CATEGORY_ID;
        let next_name = match &request.name {
            Some(raw) => {
                let validated = if existing.is_builtin {
                    validate_builtin_name(raw)?
                } else {
                    validate_custom_name(raw)?
                };
                ensure_unique_category_name(&tx, &validated, Some(id))?;
                validated
            }
            None => existing.name.clone(),
        };
        let next_icon = request.icon.unwrap_or(existing.icon);
        let next_color = match &request.color {
            Some(raw) => validate_category_color(raw, "color")?,
            None => existing.color.clone(),
        };
        let next_enabled = request.enabled.unwrap_or(existing.enabled);
        let next_fold = request.fold_in_focused.unwrap_or(existing.fold_in_focused);
        let next_mute = request
            .mute_notifications
            .unwrap_or(existing.mute_notifications);

        if is_personal && (!next_enabled || next_fold || next_mute) {
            return Err(AppError::validation("id"));
        }

        let (next_auto_rule, auto_rule_changed) = match &request.auto_rule {
            None => (existing.auto_rule.clone(), false),
            Some(None) => (None, existing.auto_rule.is_some()),
            Some(Some(rule)) => {
                if is_personal {
                    return Err(AppError::validation("autoRule"));
                }
                let cleaned = validate_auto_rule(rule)?;
                let changed = cleaned != existing.auto_rule;
                (cleaned, changed)
            }
        };
        let next_auto_rule_json = next_auto_rule
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;

        tx.execute(
            "UPDATE mail_categories
             SET name = ?2, icon = ?3, color = ?4, enabled = ?5,
                 fold_in_focused = ?6, mute_notifications = ?7,
                 auto_rule_json = ?8, updated_at = ?9
             WHERE id = ?1",
            params![
                id,
                next_name,
                next_icon.as_db_str(),
                next_color,
                i64::from(next_enabled),
                i64::from(next_fold),
                i64::from(next_mute),
                next_auto_rule_json,
                now,
            ],
        )?;

        let enabled_changed = existing.enabled != next_enabled;
        if request.apply_to_existing.unwrap_or(false) || auto_rule_changed || enabled_changed {
            recompute_all_auto_assignments_in_tx(&tx, &now)?;
        }

        let counts = category_inbox_counts(&tx, None, None)?;
        let row = load_raw_categories(&tx)?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
        tx.commit()?;
        Ok(to_def(row, &counts))
    }

    pub(crate) fn delete_mail_category(&mut self, id: &str) -> Result<(), AppError> {
        let trimmed = id.trim();
        if trimmed.is_empty()
            || matches!(
                trimmed,
                PERSONAL_CATEGORY_ID | NOTIFICATIONS_CATEGORY_ID | NEWSLETTERS_CATEGORY_ID
            )
        {
            return Err(AppError::validation("id"));
        }
        let now = now_iso();
        let tx = self.db.transaction()?;
        let deleted = tx.execute(
            "DELETE FROM mail_categories WHERE id = ?1 AND is_builtin = 0",
            [trimmed],
        )?;
        if deleted == 0 {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        // Clean references in small config tables (message_category_overrides and
        // message_assigned_categories cascade automatically via FOREIGN KEY).
        tx.execute(
            "UPDATE sender_rules SET category_override = NULL, updated_at = ?2 WHERE category_override = ?1",
            params![trimmed, now],
        )?;
        tx.execute(
            "DELETE FROM sender_rules
             WHERE is_priority = 0 AND is_blocked = 0
               AND category_override IS NULL AND show_in_main_list = 0",
            [],
        )?;
        tx.execute(
            "UPDATE mail_rules SET set_category = NULL, updated_at = ?2 WHERE set_category = ?1",
            params![trimmed, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn reorder_mail_categories(
        &mut self,
        category_ids: &[MailCategory],
    ) -> Result<Vec<MailCategoryDef>, AppError> {
        let now = now_iso();
        let tx = self.db.transaction()?;
        let existing = load_raw_categories(&tx)?;
        let existing_ids: HashSet<&str> = existing.iter().map(|c| c.id.as_str()).collect();

        let mut ordered: Vec<String> = Vec::with_capacity(existing.len());
        ordered.push(PERSONAL_CATEGORY_ID.to_owned());
        let mut seen: HashSet<String> = HashSet::from([PERSONAL_CATEGORY_ID.to_owned()]);

        for cat in category_ids {
            let id = cat.as_str();
            if existing_ids.contains(id) && seen.insert(id.to_owned()) {
                ordered.push(id.to_owned());
            }
        }
        for row in &existing {
            if seen.insert(row.id.clone()) {
                ordered.push(row.id.clone());
            }
        }

        let mut update = tx.prepare_cached(
            "UPDATE mail_categories SET sort_order = ?2, updated_at = ?3 WHERE id = ?1",
        )?;
        for (idx, id) in ordered.iter().enumerate() {
            let order = (idx as i32) * 10;
            update.execute(params![id, order, now])?;
        }
        drop(update);

        if load_enabled_auto_rules(&tx)?.len() >= 2 {
            recompute_all_auto_assignments_in_tx(&tx, &now)?;
        }

        let counts = category_inbox_counts(&tx, None, None)?;
        let next = load_raw_categories(&tx)?;
        tx.commit()?;
        Ok(next.into_iter().map(|r| to_def(r, &counts)).collect())
    }

    /// Sets or clears per-message manual category overrides for up to `MAX_CATEGORY_BATCH` emails.
    pub(crate) fn set_emails_category(
        &mut self,
        request: &SetEmailsCategoryRequest,
    ) -> Result<(SetEmailsCategoryOutcome, ArchiveEffects), AppError> {
        if request.email_ids.is_empty() || request.email_ids.len() > MAX_CATEGORY_BATCH {
            return Err(AppError::validation("emailIds"));
        }
        let now = now_iso();
        let tx = self.db.transaction()?;
        if let Some(cat) = &request.category
            && !category_exists_and_enabled(&tx, cat)?
        {
            return Err(AppError::validation("category"));
        }

        let mut lookup = tx.prepare_cached(
            "SELECT m.id, m.account_id, m.mailbox_source_id,
                    (SELECT archive_key FROM organization_keys WHERE message_id=m.id)
             FROM messages m
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             WHERE m.id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)",
        )?;
        let mut read_prev = tx.prepare_cached(
            "SELECT category_id FROM message_category_overrides
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
        )?;
        let mut upsert = tx.prepare_cached(
            "INSERT INTO message_category_overrides(
                 account_id, mailbox_source_id, archive_key, category_id, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(account_id, mailbox_source_id, archive_key)
             DO UPDATE SET category_id = excluded.category_id, updated_at = excluded.updated_at",
        )?;
        let mut delete = tx.prepare_cached(
            "DELETE FROM message_category_overrides
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
        )?;

        let mut processed_count = 0u32;
        let mut changed_count = 0u32;
        let mut previous_overrides = Vec::new();
        let mut seen_keys = HashSet::new();
        let mut account_ids = BTreeSet::new();
        let mut email_ids = Vec::new();

        for email_id in &request.email_ids {
            let Some((id, account_id, source_id, archive_key)) = lookup
                .query_row([email_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })
                .optional()?
            else {
                continue;
            };
            if !seen_keys.insert((account_id.clone(), source_id.clone(), archive_key.clone())) {
                continue;
            }
            processed_count += 1;
            let prev_raw: Option<String> = read_prev
                .query_row(params![&account_id, &source_id, &archive_key], |r| r.get(0))
                .optional()?;
            let prev_cat = prev_raw.as_deref().and_then(MailCategory::from_db_str);
            let version = super::organization::decide(
                &tx,
                &account_id,
                &source_id,
                &archive_key,
                "category",
                request.category.is_none(),
            )?;
            previous_overrides.push(PreviousEmailCategoryOverride {
                undo_version: Some(version.to_string()),
                email_id: id.clone(),
                category: prev_cat.clone(),
            });
            if prev_cat != request.category {
                match &request.category {
                    Some(cat) => {
                        upsert.execute(params![
                            &account_id,
                            &source_id,
                            &archive_key,
                            cat.as_str(),
                            &now
                        ])?;
                    }
                    None => {
                        delete.execute(params![&account_id, &source_id, &archive_key])?;
                    }
                }
                changed_count += 1;
                account_ids.insert(account_id);
                email_ids.push(id);
            }
        }
        drop(lookup);
        drop(read_prev);
        drop(upsert);
        drop(delete);
        tx.commit()?;

        Ok((
            SetEmailsCategoryOutcome {
                processed_count,
                changed_count,
                previous_overrides,
            },
            ArchiveEffects {
                account_ids: account_ids.into_iter().collect(),
                email_ids,
                changed_count,
            },
        ))
    }

    /// Restores prior per-message manual category overrides returned by `set_emails_category`.
    pub(crate) fn restore_emails_category(
        &mut self,
        request: &RestoreEmailsCategoryRequest,
    ) -> Result<ArchiveEffects, AppError> {
        if request.entries.is_empty() || request.entries.len() > MAX_CATEGORY_BATCH {
            return Err(AppError::validation("entries"));
        }
        let now = now_iso();
        let tx = self.db.transaction()?;
        let mut lookup = tx.prepare_cached(
            "SELECT m.id, m.account_id, m.mailbox_source_id,
                    (SELECT archive_key FROM organization_keys WHERE message_id=m.id)
             FROM messages m
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             WHERE m.id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)",
        )?;
        let mut upsert = tx.prepare_cached(
            "INSERT INTO message_category_overrides(
                 account_id, mailbox_source_id, archive_key, category_id, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(account_id, mailbox_source_id, archive_key)
             DO UPDATE SET category_id = excluded.category_id, updated_at = excluded.updated_at",
        )?;
        let mut delete = tx.prepare_cached(
            "DELETE FROM message_category_overrides
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
        )?;

        let mut account_ids = BTreeSet::new();
        let mut email_ids = Vec::new();
        for entry in &request.entries {
            let Some((id, account_id, source_id, archive_key)) = lookup
                .query_row([&entry.email_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })
                .optional()?
            else {
                continue;
            };
            let version = entry
                .undo_version
                .as_deref()
                .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
            super::organization::verify(
                &tx,
                &account_id,
                &source_id,
                &archive_key,
                "category",
                version,
            )?;
            super::organization::decide(
                &tx,
                &account_id,
                &source_id,
                &archive_key,
                "category",
                entry.category.is_none(),
            )?;
            match &entry.category {
                Some(cat) if category_exists(&tx, cat)? => {
                    upsert.execute(params![
                        &account_id,
                        &source_id,
                        &archive_key,
                        cat.as_str(),
                        &now
                    ])?;
                }
                _ => {
                    delete.execute(params![&account_id, &source_id, &archive_key])?;
                }
            }
            account_ids.insert(account_id);
            email_ids.push(id);
        }
        drop(lookup);
        drop(upsert);
        drop(delete);
        tx.commit()?;
        let changed_count = u32::try_from(email_ids.len()).unwrap_or(u32::MAX);
        Ok(ArchiveEffects {
            account_ids: account_ids.into_iter().collect(),
            email_ids,
            changed_count,
        })
    }

    /// Returns true if the message's effective category has `mute_notifications = 1`.
    pub(crate) fn is_message_category_muted(&self, message_id: &str) -> bool {
        let Ok(plan) = super::messages::CategoryQueryPlan::load(&self.db) else {
            return false;
        };
        let cat_expr = plan.effective_category_sql("m");
        let sql = format!(
            "SELECT EXISTS (
                 SELECT 1 FROM mail_categories mc
                 WHERE mc.id = ({cat_expr}) AND mc.enabled = 1 AND mc.mute_notifications = 1
             )
             FROM messages m
             WHERE m.id = ?1"
        );
        self.db
            .prepare_cached(&sql)
            .and_then(|mut stmt| stmt.query_row([message_id], |row| row.get::<_, bool>(0)))
            .unwrap_or(false)
    }

    /// Batch version of `is_message_category_muted` that loads `CategoryQueryPlan`
    /// and prepares the statement once for the entire slice.
    pub(crate) fn muted_category_message_ids(
        &self,
        message_ids: &[String],
    ) -> std::collections::HashSet<String> {
        let mut muted = std::collections::HashSet::new();
        if message_ids.is_empty() {
            return muted;
        }
        let Ok(plan) = super::messages::CategoryQueryPlan::load(&self.db) else {
            return muted;
        };
        let cat_expr = plan.effective_category_sql("m");
        let sql = format!(
            "SELECT EXISTS (
                 SELECT 1 FROM mail_categories mc
                 WHERE mc.id = ({cat_expr}) AND mc.enabled = 1 AND mc.mute_notifications = 1
             )
             FROM messages m
             WHERE m.id = ?1"
        );
        let Ok(mut stmt) = self.db.prepare_cached(&sql) else {
            return muted;
        };
        for id in message_ids {
            if stmt
                .query_row([id.as_str()], |row| row.get::<_, bool>(0))
                .unwrap_or(false)
            {
                muted.insert(id.clone());
            }
        }
        muted
    }

    /// Exports custom categories and non-default built-in categories for E2EE sync & backup.
    pub(crate) fn export_synced_mail_categories(
        &self,
    ) -> Result<Vec<SyncedMailCategoryPayload>, AppError> {
        let rows = load_raw_categories(&self.db)?;
        Ok(rows
            .into_iter()
            .filter(|r| {
                if !r.is_builtin {
                    return true;
                }
                // Export built-in categories only when customized from defaults.
                match r.id.as_str() {
                    PERSONAL_CATEGORY_ID => {
                        !r.name.is_empty() || r.icon != CategoryIcon::User || r.color != "#2563eb"
                    }
                    NOTIFICATIONS_CATEGORY_ID => {
                        !r.name.is_empty()
                            || r.icon != CategoryIcon::Notification
                            || r.color != "#d97706"
                            || r.sort_order != 10
                            || !r.enabled
                            || !r.fold_in_focused
                            || r.mute_notifications
                            || r.auto_rule.is_some()
                    }
                    NEWSLETTERS_CATEGORY_ID => {
                        !r.name.is_empty()
                            || r.icon != CategoryIcon::News
                            || r.color != "#16a34a"
                            || r.sort_order != 20
                            || !r.enabled
                            || !r.fold_in_focused
                            || r.mute_notifications
                            || r.auto_rule.is_some()
                    }
                    _ => true,
                }
            })
            .map(|r| SyncedMailCategoryPayload {
                id: r.id,
                is_builtin: r.is_builtin,
                name: r.name,
                icon: r.icon,
                color: r.color,
                sort_order: r.sort_order,
                enabled: r.enabled,
                fold_in_focused: r.fold_in_focused,
                mute_notifications: r.mute_notifications,
                auto_rule: r.auto_rule,
            })
            .collect())
    }
}

pub(crate) fn validate_synced_mail_category(
    payload: &SyncedMailCategoryPayload,
) -> Result<(String, String, String), AppError> {
    let id = payload.id.trim();
    if id.is_empty() || id.len() > 64 || id.chars().any(char::is_control) {
        return Err(AppError::new(ErrorCode::SyncCorruptData));
    }
    let is_builtin = matches!(
        id,
        PERSONAL_CATEGORY_ID | NOTIFICATIONS_CATEGORY_ID | NEWSLETTERS_CATEGORY_ID
    );
    let name = if is_builtin {
        validate_builtin_name(&payload.name)
            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?
    } else {
        validate_custom_name(&payload.name)
            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?
    };
    let color = validate_category_color(&payload.color, "color")
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    Ok((id.to_owned(), name, color))
}

impl Storage {
    pub(crate) fn apply_synced_mail_category(
        &mut self,
        payload: &SyncedMailCategoryPayload,
        timestamp: &str,
    ) -> Result<(), AppError> {
        let (id, name, color) = validate_synced_mail_category(payload)?;
        let id = id.as_str();
        let is_builtin = matches!(
            id,
            PERSONAL_CATEGORY_ID | NOTIFICATIONS_CATEGORY_ID | NEWSLETTERS_CATEGORY_ID
        );
        let is_personal = id == PERSONAL_CATEGORY_ID;
        let enabled = if is_personal { true } else { payload.enabled };
        let fold_in_focused = if is_personal {
            false
        } else {
            payload.fold_in_focused
        };
        let mute_notifications = if is_personal {
            false
        } else {
            payload.mute_notifications
        };
        let auto_rule = if is_personal {
            None
        } else {
            match &payload.auto_rule {
                Some(r) => validate_auto_rule(r).unwrap_or(None),
                None => None,
            }
        };
        let auto_rule_json = auto_rule
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;

        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO mail_categories(
                 id, is_builtin, name, icon, color, sort_order, enabled,
                 fold_in_focused, mute_notifications, auto_rule_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name,
                 icon = excluded.icon,
                 color = excluded.color,
                 sort_order = excluded.sort_order,
                 enabled = excluded.enabled,
                 fold_in_focused = excluded.fold_in_focused,
                 mute_notifications = excluded.mute_notifications,
                 auto_rule_json = excluded.auto_rule_json,
                 updated_at = excluded.updated_at",
            params![
                id,
                i64::from(is_builtin),
                name,
                payload.icon.as_db_str(),
                color,
                if is_personal { 0 } else { payload.sort_order },
                i64::from(enabled),
                i64::from(fold_in_focused),
                i64::from(mute_notifications),
                auto_rule_json,
                timestamp,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn delete_synced_mail_category(&mut self, id: &str) -> Result<(), AppError> {
        let builtin_defaults = match id {
            PERSONAL_CATEGORY_ID => Some((CategoryIcon::User, "#2563eb", 0i32, 0i64)),
            NOTIFICATIONS_CATEGORY_ID => Some((CategoryIcon::Notification, "#d97706", 10i32, 1i64)),
            NEWSLETTERS_CATEGORY_ID => Some((CategoryIcon::News, "#16a34a", 20i32, 1i64)),
            _ => None,
        };
        if let Some((icon, color, sort_order, fold_in_focused)) = builtin_defaults {
            // A tombstone for a built-in means another device restored it to seeded defaults.
            let now = now_iso();
            let tx = self.db.transaction()?;
            tx.execute(
                "UPDATE mail_categories
                 SET name = '', icon = ?2, color = ?3, sort_order = ?4, enabled = 1,
                     fold_in_focused = ?5, mute_notifications = 0, auto_rule_json = NULL,
                     updated_at = ?6
                 WHERE id = ?1",
                params![
                    id,
                    icon.as_db_str(),
                    color,
                    sort_order,
                    fold_in_focused,
                    now
                ],
            )?;
            recompute_all_auto_assignments_in_tx(&tx, &now)?;
            tx.commit()?;
            return Ok(());
        }
        let _ = self.delete_mail_category(id);
        Ok(())
    }
}
