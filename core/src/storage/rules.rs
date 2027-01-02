//! Incoming mail automation rules (Issue #727): header-based matching,
//! multi-rule cascade with priority conflict resolution, incremental arrival
//! idempotency, dry-run preview, and manual batch execution.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{
    Connection, OptionalExtension, Transaction, params, params_from_iter, types::Value,
};
use uuid::Uuid;

use super::Storage;
use super::archives::ArchiveEffects;
use super::messages::blocked_sql;
use super::moves::MoveMode;
use super::tags::parse_canonical_uuid;
use crate::accounts::backend::MailBackend;
use crate::error::{AppError, ErrorCode};
use crate::mail::{
    FolderOrigin, MAX_MAIL_RULES, MAX_MANUAL_RULE_BATCH, MAX_RULE_CONDITION_VALUES,
    MAX_RULE_CONDITIONS, MAX_RULE_NAME_CHARS, MAX_RULE_VALUE_CHARS, MailAddress, MailCategory,
    MailRule, MailRuleActions, MailRuleCondition, MailRuleMatchMode, MailRulePreview,
    MailRulePreviewSample, MailRuleRunOutcome, MailRuleTextOp, RunMailRuleRequest,
    SetEmailTagsRequest, UpsertMailRuleRequest,
};

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Side effects collected when automatic or manual incoming rules run.
#[derive(Clone, Debug, Default)]
pub(crate) struct IncomingRuleEffects {
    pub notifications: crate::events::NotificationChecks,
    /// Accounts whose server write-back worker needs waking (flags, moves, or deletions).
    pub wake_accounts: BTreeSet<String>,
    /// Whether any local tag bindings were added.
    pub tags_changed: bool,
    /// Affected accounts and sampled message IDs for `MailStateChanged`.
    pub affected: ArchiveEffects,
}

#[derive(Clone, Debug)]
struct StoredRule {
    rule: MailRule,
    move_to_folder_remote_name: Option<String>,
    move_target_is_pop3_local: bool,
}

#[derive(Clone, Debug)]
struct RuleCandidateMessage {
    id: String,
    account_id: String,
    mailbox_source_id: String,
    archive_key: String,
    from_name: Option<String>,
    from_address: String,
    addresses_valid: bool,
    to_addresses: Vec<MailAddress>,
    cc_addresses: Vec<MailAddress>,
    subject: String,
    has_attachment: bool,
    received_at: String,
    body_state: String,
    is_blocked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MergedDisposition {
    MoveToFolder {
        folder_id: String,
        is_pop3_local: bool,
    },
    MoveToTrash,
}

#[derive(Clone, Debug, Default)]
struct MergedActions {
    tag_ids: BTreeSet<String>,
    skip_inbox: bool,
    disposition: Option<MergedDisposition>,
    mark_read: bool,
    mark_starred: bool,
    mute_notification: bool,
    set_category: Option<MailCategory>,
    matched_rule_ids: Vec<String>,
}

pub(crate) fn validate_name(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_RULE_NAME_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return Err(AppError::validation("name"));
    }
    Ok(trimmed.to_owned())
}

fn validate_text_values(
    op: MailRuleTextOp,
    values: &[String],
    field: &'static str,
) -> Result<Vec<String>, AppError> {
    if values.is_empty() || values.len() > MAX_RULE_CONDITION_VALUES {
        return Err(AppError::validation(field));
    }
    let mut cleaned = Vec::with_capacity(values.len());
    let mut seen = HashSet::new();
    for raw in values {
        let mut val = raw.trim().to_owned();
        if op == MailRuleTextOp::DomainEquals {
            val = val.trim_start_matches('@').trim().to_ascii_lowercase();
            if val.is_empty() || val.contains('@') || val.chars().any(char::is_whitespace) {
                return Err(AppError::validation(field));
            }
        }
        if val.is_empty()
            || val.chars().count() > MAX_RULE_VALUE_CHARS
            || val.chars().any(char::is_control)
        {
            return Err(AppError::validation(field));
        }
        let dedup = val.to_lowercase();
        if seen.insert(dedup) {
            cleaned.push(val);
        }
    }
    if cleaned.is_empty() {
        return Err(AppError::validation(field));
    }
    Ok(cleaned)
}

pub(crate) fn validate_conditions(
    conditions: &[MailRuleCondition],
) -> Result<Vec<MailRuleCondition>, AppError> {
    if conditions.is_empty() || conditions.len() > MAX_RULE_CONDITIONS {
        return Err(AppError::validation("conditions"));
    }
    let mut cleaned = Vec::with_capacity(conditions.len());
    for cond in conditions {
        match cond {
            MailRuleCondition::From { op, values } => {
                cleaned.push(MailRuleCondition::From {
                    op: *op,
                    values: validate_text_values(*op, values, "conditions")?,
                });
            }
            MailRuleCondition::Recipient { op, values } => {
                cleaned.push(MailRuleCondition::Recipient {
                    op: *op,
                    values: validate_text_values(*op, values, "conditions")?,
                });
            }
            MailRuleCondition::Subject { op, values } => {
                if *op == MailRuleTextOp::DomainEquals {
                    return Err(AppError::validation("conditions"));
                }
                cleaned.push(MailRuleCondition::Subject {
                    op: *op,
                    values: validate_text_values(*op, values, "conditions")?,
                });
            }
            MailRuleCondition::Attachment { has_attachment } => {
                cleaned.push(MailRuleCondition::Attachment {
                    has_attachment: *has_attachment,
                });
            }
        }
    }
    Ok(cleaned)
}

pub(crate) fn has_any_action(actions: &MailRuleActions) -> bool {
    !actions.tag_ids.is_empty()
        || actions.skip_inbox
        || actions.move_to_folder_id.is_some()
        || actions.mark_read
        || actions.mark_starred
        || actions.mute_notification
        || actions.move_to_trash
        || actions.set_category.is_some()
}

fn address_domain(addr: &str) -> Option<&str> {
    let trimmed = addr.trim();
    let (_, domain) = trimmed.rsplit_once('@')?;
    (!domain.is_empty()).then_some(domain)
}

fn text_matches_chip(text: &str, op: MailRuleTextOp, chip: &str) -> bool {
    let text_lower = text.to_lowercase();
    let chip_lower = chip.to_lowercase();
    match op {
        MailRuleTextOp::Contains => text_lower.contains(&chip_lower),
        MailRuleTextOp::NotContains => !text_lower.contains(&chip_lower),
        MailRuleTextOp::Equals => text_lower.trim() == chip_lower.trim(),
        MailRuleTextOp::DomainEquals => address_domain(&text_lower)
            .is_some_and(|dom| dom.eq_ignore_ascii_case(chip_lower.trim_start_matches('@'))),
        MailRuleTextOp::StartsWith => text_lower.trim_start().starts_with(&chip_lower),
        MailRuleTextOp::EndsWith => text_lower.trim_end().ends_with(&chip_lower),
    }
}

fn address_matches_chip(addr: &MailAddress, op: MailRuleTextOp, chip: &str) -> bool {
    match op {
        MailRuleTextOp::DomainEquals => text_matches_chip(&addr.address, op, chip),
        MailRuleTextOp::NotContains => {
            text_matches_chip(&addr.address, op, chip)
                && addr
                    .name
                    .as_deref()
                    .is_none_or(|name| text_matches_chip(name, op, chip))
        }
        _ => {
            text_matches_chip(&addr.address, op, chip)
                || addr
                    .name
                    .as_deref()
                    .is_some_and(|name| text_matches_chip(name, op, chip))
        }
    }
}

fn condition_matches(msg: &RuleCandidateMessage, cond: &MailRuleCondition) -> bool {
    match cond {
        MailRuleCondition::From { op, values } => {
            let sender = MailAddress {
                name: msg.from_name.clone(),
                address: msg.from_address.clone(),
            };
            if *op == MailRuleTextOp::NotContains {
                values
                    .iter()
                    .all(|chip| address_matches_chip(&sender, *op, chip))
            } else {
                values
                    .iter()
                    .any(|chip| address_matches_chip(&sender, *op, chip))
            }
        }
        MailRuleCondition::Recipient { op, values } => {
            let recipients = msg.to_addresses.iter().chain(msg.cc_addresses.iter());
            if *op == MailRuleTextOp::NotContains {
                // None of the chips may appear in any To/Cc recipient.
                values.iter().all(|chip| {
                    recipients
                        .clone()
                        .all(|addr| address_matches_chip(addr, *op, chip))
                })
            } else {
                values.iter().any(|chip| {
                    recipients
                        .clone()
                        .any(|addr| address_matches_chip(addr, *op, chip))
                })
            }
        }
        MailRuleCondition::Subject { op, values } => {
            if *op == MailRuleTextOp::NotContains {
                values
                    .iter()
                    .all(|chip| text_matches_chip(&msg.subject, *op, chip))
            } else {
                values
                    .iter()
                    .any(|chip| text_matches_chip(&msg.subject, *op, chip))
            }
        }
        MailRuleCondition::Attachment { has_attachment } => msg.has_attachment == *has_attachment,
    }
}

fn rule_matches(msg: &RuleCandidateMessage, rule: &MailRule) -> bool {
    if let Some(account_id) = rule.account_id.as_deref()
        && account_id != msg.account_id
    {
        return false;
    }
    if rule.conditions.is_empty() {
        return false;
    }
    match rule.match_mode {
        MailRuleMatchMode::All => rule.conditions.iter().all(|c| condition_matches(msg, c)),
        MailRuleMatchMode::Any => rule.conditions.iter().any(|c| condition_matches(msg, c)),
    }
}

fn merge_rules_for_message(msg: &RuleCandidateMessage, rules: &[StoredRule]) -> MergedActions {
    let mut merged = MergedActions::default();
    if msg.is_blocked {
        return merged;
    }
    for stored in rules {
        let rule = &stored.rule;
        if !rule.enabled || !rule_matches(msg, rule) {
            continue;
        }
        merged.matched_rule_ids.push(rule.id.clone());
        for tag_id in &rule.actions.tag_ids {
            merged.tag_ids.insert(tag_id.clone());
        }
        merged.skip_inbox |= rule.actions.skip_inbox;
        merged.mark_read |= rule.actions.mark_read;
        merged.mark_starred |= rule.actions.mark_starred;
        merged.mute_notification |= rule.actions.mute_notification;
        if merged.set_category.is_none() && rule.actions.set_category.is_some() {
            merged.set_category = rule.actions.set_category.clone();
        }
        if merged.disposition.is_none() {
            if rule.actions.move_to_trash {
                merged.disposition = Some(MergedDisposition::MoveToTrash);
            } else if let Some(folder_id) = &rule.actions.move_to_folder_id {
                merged.disposition = Some(MergedDisposition::MoveToFolder {
                    folder_id: folder_id.clone(),
                    is_pop3_local: stored.move_target_is_pop3_local,
                });
            }
        }
        if rule.stop_processing {
            break;
        }
    }
    // If the message is moving out of INBOX or into Trash, skip_inbox (local archive)
    // is redundant and must not hide it if the user later restores it to INBOX.
    if merged.disposition.is_some() {
        merged.skip_inbox = false;
    }
    merged
}

fn load_rule_tags(conn: &Connection) -> Result<HashMap<String, Vec<String>>, AppError> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    let mut stmt = conn.prepare_cached(
        "SELECT rt.rule_id, rt.tag_id
         FROM mail_rule_tags rt
         JOIN mail_tags t ON t.id = rt.tag_id
         ORDER BY t.sort_order ASC, t.created_at ASC, t.id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (rule_id, tag_id) = row?;
        map.entry(rule_id).or_default().push(tag_id);
    }
    Ok(map)
}

fn resolve_remote_folder_id(
    conn: &Connection,
    account_id: &str,
    remote_name: &str,
) -> Result<Option<String>, AppError> {
    Ok(conn
        .prepare_cached(
            "SELECT f.id
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             WHERE f.account_id = ?1 AND f.origin = 'remote' AND f.remote_name = ?2
               AND f.selectable = 1 AND f.role <> 'drafts'
               AND NOT EXISTS (SELECT 1 FROM json_each(f.attributes) WHERE lower(value) IN ('\\all', '\\allmail'))
             LIMIT 1",
        )?
        .query_row(params![account_id, remote_name], |row| row.get(0))
        .optional()?)
}

fn list_stored_rules_in(
    conn: &Connection,
    backends: &HashMap<String, super::AccountBackend>,
) -> Result<Vec<StoredRule>, AppError> {
    let mut tags_by_rule = load_rule_tags(conn)?;
    let mut stmt = conn.prepare_cached(
        "SELECT r.id, r.name, r.enabled, r.sort_order, r.account_id, r.match_mode, r.conditions_json,
                r.skip_inbox, r.move_to_folder_id,
                CASE
                    WHEN r.move_to_folder_id IS NOT NULL AND f.origin = 'remote' THEN f.remote_name
                    ELSE r.move_to_folder_remote_name
                END,
                r.mark_read, r.mark_starred, r.mute_notification, r.move_to_trash,
                r.set_category, r.stop_processing, r.hit_count, r.last_hit_at, r.created_at, r.updated_at
         FROM mail_rules r
         LEFT JOIN folders f ON f.id = r.move_to_folder_id
         ORDER BY r.sort_order ASC, r.created_at ASC, r.id ASC",
    )?;
    type RawRow = (
        String,
        String,
        bool,
        i32,
        Option<String>,
        String,
        String,
        bool,
        Option<String>,
        Option<String>,
        bool,
        bool,
        bool,
        bool,
        Option<String>,
        bool,
        i64,
        Option<String>,
        String,
        String,
    );
    let rows = stmt
        .query_map([], |row| {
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
                row.get(11)?,
                row.get(12)?,
                row.get(13)?,
                row.get(14)?,
                row.get(15)?,
                row.get(16)?,
                row.get(17)?,
                row.get(18)?,
                row.get(19)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<RawRow>>>()?;

    let mut out = Vec::with_capacity(rows.len());
    for (
        id,
        name,
        enabled,
        sort_order,
        account_id,
        match_mode_str,
        conditions_json,
        skip_inbox,
        mut move_to_folder_id,
        move_to_folder_remote_name,
        mark_read,
        mark_starred,
        mute_notification,
        move_to_trash,
        set_category_str,
        stop_processing,
        hit_count,
        last_hit_at,
        created_at,
        updated_at,
    ) in rows
    {
        let match_mode = MailRuleMatchMode::from_db_str(&match_mode_str)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        let conditions: Vec<MailRuleCondition> = serde_json::from_str(&conditions_json)
            .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
        let set_category = match set_category_str.as_deref() {
            None => None,
            Some(raw) => Some(
                MailCategory::from_db_str(raw)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?,
            ),
        };
        let mut unresolved_folder_name = None;
        if move_to_folder_id.is_none()
            && let (Some(acct_id), Some(remote_name)) =
                (account_id.as_deref(), move_to_folder_remote_name.as_deref())
        {
            if let Some(resolved) = resolve_remote_folder_id(conn, acct_id, remote_name)? {
                move_to_folder_id = Some(resolved);
            } else {
                unresolved_folder_name = Some(remote_name.to_owned());
            }
        }
        let move_target_is_pop3_local = account_id
            .as_deref()
            .and_then(|aid| backends.get(aid))
            .is_some_and(|b| b.backend == MailBackend::Pop3);
        let tag_ids = tags_by_rule.remove(&id).unwrap_or_default();
        out.push(StoredRule {
            rule: MailRule {
                id,
                name,
                enabled,
                sort_order,
                account_id,
                match_mode,
                conditions,
                actions: MailRuleActions {
                    tag_ids,
                    skip_inbox,
                    move_to_folder_id,
                    mark_read,
                    mark_starred,
                    mute_notification,
                    move_to_trash,
                    set_category,
                },
                stop_processing,
                hit_count: u32::try_from(hit_count.max(0)).unwrap_or(u32::MAX),
                last_hit_at,
                unresolved_folder_name,
                created_at,
                updated_at,
            },
            move_to_folder_remote_name,
            move_target_is_pop3_local,
        });
    }
    Ok(out)
}

fn validate_and_resolve_folder_target(
    conn: &Connection,
    backends: &HashMap<String, super::AccountBackend>,
    account_id: Option<&str>,
    move_to_folder_id: Option<&str>,
    move_to_trash: bool,
) -> Result<(Option<String>, Option<String>, bool), AppError> {
    let Some(folder_id) = move_to_folder_id else {
        return Ok((None, None, false));
    };
    if move_to_trash {
        return Err(AppError::validation("actions.moveToFolderId"));
    }
    let Some(acct_id) = account_id else {
        return Err(AppError::validation("actions.moveToFolderId"));
    };
    let dispatch = backends
        .get(acct_id)
        .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;

    type FolderRow = (String, String, String, bool, String, bool);
    let row: Option<FolderRow> = conn
        .prepare_cached(
            "SELECT f.account_id, f.origin, f.role, f.selectable, f.remote_name,
                    EXISTS (SELECT 1 FROM json_each(f.attributes) WHERE lower(value) IN ('\\all', '\\allmail'))
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             WHERE f.id = ?1",
        )?
        .query_row([folder_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .optional()?;
    let Some((folder_account_id, origin, role, selectable, remote_name, is_all_mail)) = row else {
        return Err(AppError::validation("actions.moveToFolderId"));
    };
    if !selectable {
        return Err(AppError::validation("actions.moveToFolderId"));
    }
    match dispatch.backend {
        MailBackend::ImapSmtp | MailBackend::Graph | MailBackend::Ews => {
            if folder_account_id != acct_id
                || origin != FolderOrigin::Remote.as_db_str()
                || matches!(role.as_str(), "inbox" | "drafts" | "trash")
                || is_all_mail
            {
                return Err(AppError::validation("actions.moveToFolderId"));
            }
            Ok((Some(folder_id.to_owned()), Some(remote_name), false))
        }
        MailBackend::Pop3 => {
            let target_backend = backends.get(&folder_account_id).map(|b| b.backend);
            if target_backend != Some(MailBackend::Local)
                || origin != FolderOrigin::Local.as_db_str()
                || role != "other"
            {
                return Err(AppError::validation("actions.moveToFolderId"));
            }
            Ok((Some(folder_id.to_owned()), None, true))
        }
        MailBackend::Local => Err(AppError::validation("accountId")),
    }
}

fn validate_tag_ids(conn: &Connection, tag_ids: &[String]) -> Result<Vec<String>, AppError> {
    let mut out = Vec::with_capacity(tag_ids.len());
    let mut seen = HashSet::new();
    for raw in tag_ids {
        let id = parse_canonical_uuid(raw, "actions.tagIds")?;
        if !seen.insert(id.clone()) {
            continue;
        }
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_tags WHERE id = ?1)",
            [&id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(AppError::validation("actions.tagIds"));
        }
        out.push(id);
    }
    Ok(out)
}

fn validate_account_scope(
    backends: &HashMap<String, super::AccountBackend>,
    account_id: Option<&str>,
) -> Result<Option<String>, AppError> {
    let Some(raw) = account_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let dispatch = backends
        .get(raw)
        .ok_or_else(|| AppError::validation("accountId"))?;
    if dispatch.backend == MailBackend::Local {
        return Err(AppError::validation("accountId"));
    }
    Ok(Some(raw.to_owned()))
}

fn candidate_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RuleCandidateMessage> {
    let id: String = row.get(0)?;
    let archive_key: String = row.get(3)?;
    let to_json: String = row.get(6)?;
    let cc_json: String = row.get(7)?;
    let to = serde_json::from_str(&to_json);
    let cc = serde_json::from_str(&cc_json);
    Ok(RuleCandidateMessage {
        id,
        account_id: row.get(1)?,
        mailbox_source_id: row.get(2)?,
        archive_key,
        from_name: row.get(4)?,
        from_address: row.get(5)?,
        addresses_valid: to.is_ok() && cc.is_ok(),
        to_addresses: to.unwrap_or_default(),
        cc_addresses: cc.unwrap_or_default(),
        subject: row.get(8)?,
        has_attachment: row.get(9)?,
        received_at: row.get(10)?,
        body_state: row.get(11)?,
        is_blocked: row.get(12)?,
    })
}

fn update_rule_categories(
    tx: &Transaction<'_>,
    updates: &[(String, String, String, String, MailCategory)],
    timestamp: &str,
) -> Result<(), AppError> {
    if updates.is_empty() {
        return Ok(());
    }
    let mut upsert_assigned = tx.prepare_cached(
        "INSERT INTO message_assigned_categories(
             account_id, mailbox_source_id, archive_key, source, category_id, updated_at
         ) VALUES (?1, ?2, ?3, 'rule', ?4, ?5)
         ON CONFLICT(account_id, mailbox_source_id, archive_key, source)
         DO UPDATE SET category_id = excluded.category_id, updated_at = excluded.updated_at",
    )?;
    let mut by_id =
        tx.prepare_cached("UPDATE messages SET rule_category = ?1, updated_at = ?2 WHERE id = ?3")?;
    for (id, account_id, source_id, archive_key, category) in updates {
        upsert_assigned.execute(params![
            account_id,
            source_id,
            archive_key,
            category.as_db_str(),
            timestamp,
        ])?;
        // The legacy per-record column must not keep a shared category
        // alive after the provider evidence is withdrawn.
        if category.is_builtin() && archive_key.starts_with("i:") {
            by_id.execute(params![category.as_db_str(), timestamp, id])?;
        }
    }
    Ok(())
}

fn record_rule_hits(
    tx: &Transaction<'_>,
    counts: &HashMap<String, u32>,
    timestamp: &str,
) -> Result<(), AppError> {
    if counts.is_empty() {
        return Ok(());
    }
    let mut stmt = tx.prepare_cached(
        "UPDATE mail_rules SET hit_count = hit_count + ?1, last_hit_at = ?2 WHERE id = ?3",
    )?;
    for (rule_id, delta) in counts {
        if *delta > 0 {
            stmt.execute(params![i64::from(*delta), timestamp, rule_id])?;
        }
    }
    Ok(())
}

impl Storage {
    /// Returns all incoming mail rules ordered by `(sort_order, created_at, id)`.
    pub(crate) fn list_mail_rules(&self) -> Result<Vec<MailRule>, AppError> {
        let backends = self.account_backend_map()?;
        Ok(list_stored_rules_in(&self.db, &backends)?
            .into_iter()
            .map(|stored| stored.rule)
            .collect())
    }

    /// Lightweight O(1) validation of a rule draft without scanning Inbox messages.
    pub(crate) fn validate_mail_rule_draft(
        &self,
        request: &UpsertMailRuleRequest,
        has_pending_new_tags: bool,
    ) -> Result<(), AppError> {
        validate_name(&request.name)?;
        validate_conditions(&request.conditions)?;
        let backends = self.account_backend_map()?;
        let account_id = validate_account_scope(&backends, request.account_id.as_deref())?;
        validate_tag_ids(&self.db, &request.actions.tag_ids)?;
        validate_and_resolve_folder_target(
            &self.db,
            &backends,
            account_id.as_deref(),
            request.actions.move_to_folder_id.as_deref(),
            request.actions.move_to_trash,
        )?;
        if !has_any_action(&request.actions) && !has_pending_new_tags {
            return Err(AppError::validation("actions"));
        }
        if let Some(cat) = &request.actions.set_category
            && !super::categories::category_exists(&self.db, cat)?
        {
            return Err(AppError::validation("actions.setCategory"));
        }
        if let Some(raw_id) = request.id.as_deref() {
            let id = parse_canonical_uuid(raw_id, "id")?;
            let exists: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM mail_rules WHERE id = ?1)",
                [&id],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(AppError::new(ErrorCode::NotFound));
            }
        } else {
            let count: i64 = self
                .db
                .query_row("SELECT COUNT(*) FROM mail_rules", [], |r| r.get(0))?;
            if count as usize >= MAX_MAIL_RULES {
                return Err(AppError::validation("rules"));
            }
        }
        Ok(())
    }

    /// Creates or updates one incoming mail rule.
    pub(crate) fn upsert_mail_rule(
        &mut self,
        request: &UpsertMailRuleRequest,
    ) -> Result<MailRule, AppError> {
        self.upsert_mail_rule_with_new_tags(request, &[])
            .map(|(rule, _)| rule)
    }

    /// Atomically creates any missing tags and creates or updates one incoming mail rule
    /// inside a single SQLite transaction so any failure rolls back all tag creations.
    pub(crate) fn upsert_mail_rule_with_new_tags(
        &mut self,
        request: &UpsertMailRuleRequest,
        new_tag_names: &[String],
    ) -> Result<(MailRule, Vec<crate::MailTag>), AppError> {
        let name = validate_name(&request.name)?;
        let conditions = validate_conditions(&request.conditions)?;
        let backends = self.account_backend_map()?;
        let account_id = validate_account_scope(&backends, request.account_id.as_deref())?;
        let mut tag_ids = validate_tag_ids(&self.db, &request.actions.tag_ids)?;
        let (move_to_folder_id, mut move_to_folder_remote_name, _) =
            validate_and_resolve_folder_target(
                &self.db,
                &backends,
                account_id.as_deref(),
                request.actions.move_to_folder_id.as_deref(),
                request.actions.move_to_trash,
            )?;

        // When toggling/editing a synced rule whose remote folder has not synced yet,
        // preserve `move_to_folder_remote_name` if the caller opted in and kept the same account.
        if request.keep_unresolved_folder
            && !request.actions.move_to_trash
            && move_to_folder_id.is_none()
            && let (Some(raw_id), Some(acct_id)) = (request.id.as_deref(), account_id.as_deref())
            && let Ok(canonical_id) = parse_canonical_uuid(raw_id, "id")
            && let Some(existing_remote) = self
                .db
                .query_row(
                    "SELECT move_to_folder_remote_name
                     FROM mail_rules
                     WHERE id = ?1 AND account_id = ?2 AND move_to_folder_id IS NULL",
                    params![canonical_id, acct_id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten()
        {
            move_to_folder_remote_name = Some(existing_remote);
        }

        if !has_any_action(&request.actions)
            && new_tag_names.is_empty()
            && move_to_folder_remote_name.is_none()
        {
            return Err(AppError::validation("actions"));
        }
        if let Some(cat) = &request.actions.set_category
            && !super::categories::category_exists(&self.db, cat)?
        {
            return Err(AppError::validation("actions.setCategory"));
        }
        let conditions_json =
            serde_json::to_string(&conditions).map_err(|_| AppError::new(ErrorCode::Internal))?;
        let set_category = request
            .actions
            .set_category
            .as_ref()
            .map(MailCategory::as_db_str);
        let stamp = now_iso();

        let tx = self.db.transaction()?;
        let mut created_tags = Vec::with_capacity(new_tag_names.len());
        for raw_tag_name in new_tag_names {
            let (tag, created) = Self::create_or_reuse_mail_tag_in_tx(&tx, raw_tag_name)?;
            if !tag_ids.contains(&tag.id) {
                tag_ids.push(tag.id.clone());
            }
            if created {
                created_tags.push(tag);
            }
        }

        let rule_id = if let Some(raw_id) = request.id.as_deref() {
            let id = parse_canonical_uuid(raw_id, "id")?;
            let changed = tx.execute(
                "UPDATE mail_rules
                 SET name = ?2, enabled = ?3, account_id = ?4, match_mode = ?5,
                     conditions_json = ?6, skip_inbox = ?7,
                     move_to_folder_id = ?8, move_to_folder_remote_name = ?9,
                     mark_read = ?10, mark_starred = ?11, mute_notification = ?12,
                     move_to_trash = ?13, set_category = ?14, stop_processing = ?15,
                     updated_at = ?16
                 WHERE id = ?1",
                params![
                    id,
                    name,
                    request.enabled,
                    account_id,
                    request.match_mode.as_db_str(),
                    conditions_json,
                    request.actions.skip_inbox,
                    move_to_folder_id,
                    move_to_folder_remote_name,
                    request.actions.mark_read,
                    request.actions.mark_starred,
                    request.actions.mute_notification,
                    request.actions.move_to_trash,
                    set_category,
                    request.stop_processing,
                    stamp,
                ],
            )?;
            if changed == 0 {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            id
        } else {
            let count: i64 = tx.query_row("SELECT COUNT(*) FROM mail_rules", [], |r| r.get(0))?;
            if count as usize >= MAX_MAIL_RULES {
                return Err(AppError::validation("rules"));
            }
            let next_order: i32 = tx.query_row(
                "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM mail_rules",
                [],
                |r| r.get(0),
            )?;
            let id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO mail_rules (
                    id, name, enabled, sort_order, account_id, match_mode, conditions_json,
                    skip_inbox, move_to_folder_id, move_to_folder_remote_name,
                    mark_read, mark_starred, mute_notification, move_to_trash,
                    set_category, stop_processing, hit_count, last_hit_at, created_at, updated_at
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                    ?8, ?9, ?10,
                    ?11, ?12, ?13, ?14,
                    ?15, ?16, 0, NULL, ?17, ?17
                 )",
                params![
                    id,
                    name,
                    request.enabled,
                    next_order,
                    account_id,
                    request.match_mode.as_db_str(),
                    conditions_json,
                    request.actions.skip_inbox,
                    move_to_folder_id,
                    move_to_folder_remote_name,
                    request.actions.mark_read,
                    request.actions.mark_starred,
                    request.actions.mute_notification,
                    request.actions.move_to_trash,
                    set_category,
                    request.stop_processing,
                    stamp,
                ],
            )?;
            id
        };

        tx.execute("DELETE FROM mail_rule_tags WHERE rule_id = ?1", [&rule_id])?;
        if !tag_ids.is_empty() {
            let mut insert_tag =
                tx.prepare_cached("INSERT INTO mail_rule_tags (rule_id, tag_id) VALUES (?1, ?2)")?;
            for tag_id in &tag_ids {
                insert_tag.execute(params![rule_id, tag_id])?;
            }
        }
        tx.commit()?;

        let rule = self
            .list_mail_rules()?
            .into_iter()
            .find(|rule| rule.id == rule_id)
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
        Ok((rule, created_tags))
    }

    /// Deletes a rule by UUID. Returns `true` if a rule was removed.
    pub(crate) fn delete_mail_rule(&mut self, rule_id: &str) -> Result<bool, AppError> {
        let id = parse_canonical_uuid(rule_id, "ruleId")?;
        let changed = self
            .db
            .execute("DELETE FROM mail_rules WHERE id = ?1", [&id])?;
        Ok(changed > 0)
    }

    /// Reorders all existing rules according to `rule_ids`.
    pub(crate) fn reorder_mail_rules(
        &mut self,
        rule_ids: &[String],
    ) -> Result<Vec<MailRule>, AppError> {
        let tx = self.db.transaction()?;
        let mut stmt = tx.prepare("SELECT id FROM mail_rules")?;
        let existing: HashSet<String> = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        drop(stmt);
        if rule_ids.len() != existing.len() {
            return Err(AppError::validation("ruleIds"));
        }
        let mut seen = HashSet::with_capacity(rule_ids.len());
        for id in rule_ids {
            if !existing.contains(id) || !seen.insert(id.as_str()) {
                return Err(AppError::validation("ruleIds"));
            }
        }
        let stamp = now_iso();
        let mut update =
            tx.prepare("UPDATE mail_rules SET sort_order = ?1, updated_at = ?2 WHERE id = ?3")?;
        for (idx, id) in rule_ids.iter().enumerate() {
            update.execute(params![idx as i32, stamp, id])?;
        }
        drop(update);
        tx.commit()?;
        self.list_mail_rules()
    }

    fn resolve_manual_rule(
        &self,
        request: &RunMailRuleRequest,
        backends: &HashMap<String, super::AccountBackend>,
    ) -> Result<(StoredRule, Option<String>), AppError> {
        match (&request.rule_id, &request.draft) {
            (Some(raw_id), None) => {
                let id = parse_canonical_uuid(raw_id, "ruleId")?;
                let mut stored = list_stored_rules_in(&self.db, backends)?
                    .into_iter()
                    .find(|item| item.rule.id == id)
                    .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
                // Manual run explicitly executes the selected rule even if toggled off.
                stored.rule.enabled = true;
                Ok((stored, Some(id)))
            }
            (None, Some(draft)) => {
                let name = validate_name(&draft.name)?;
                let conditions = validate_conditions(&draft.conditions)?;
                if !has_any_action(&draft.actions) {
                    return Err(AppError::validation("actions"));
                }
                let account_id = validate_account_scope(backends, draft.account_id.as_deref())?;
                let tag_ids = validate_tag_ids(&self.db, &draft.actions.tag_ids)?;
                let (move_to_folder_id, move_to_folder_remote_name, is_pop3_local) =
                    validate_and_resolve_folder_target(
                        &self.db,
                        backends,
                        account_id.as_deref(),
                        draft.actions.move_to_folder_id.as_deref(),
                        draft.actions.move_to_trash,
                    )?;
                let stamp = now_iso();
                Ok((
                    StoredRule {
                        rule: MailRule {
                            id: draft
                                .id
                                .clone()
                                .unwrap_or_else(|| Uuid::new_v4().to_string()),
                            name,
                            enabled: true,
                            sort_order: 0,
                            account_id,
                            match_mode: draft.match_mode,
                            conditions,
                            actions: MailRuleActions {
                                tag_ids,
                                skip_inbox: draft.actions.skip_inbox,
                                move_to_folder_id,
                                mark_read: draft.actions.mark_read,
                                mark_starred: draft.actions.mark_starred,
                                mute_notification: draft.actions.mute_notification,
                                move_to_trash: draft.actions.move_to_trash,
                                set_category: draft.actions.set_category.clone(),
                            },
                            stop_processing: draft.stop_processing,
                            hit_count: 0,
                            last_hit_at: None,
                            unresolved_folder_name: None,
                            created_at: stamp.clone(),
                            updated_at: stamp,
                        },
                        move_to_folder_remote_name,
                        move_target_is_pop3_local: is_pop3_local,
                    },
                    None,
                ))
            }
            _ => Err(AppError::validation("ruleId")),
        }
    }

    fn load_manual_inbox_candidates(
        &self,
        account_id: Option<&str>,
        allowed_accounts: Option<&[String]>,
        include_archived: bool,
    ) -> Result<Vec<RuleCandidateMessage>, AppError> {
        if let Some(allowed) = allowed_accounts {
            if allowed.is_empty() {
                return Ok(Vec::new());
            }
            if let Some(acct) = account_id
                && !allowed.iter().any(|id| id == acct)
            {
                return Ok(Vec::new());
            }
        }

        // Step 1: resolve the small set of matching inbox folders first so each
        // per-folder `messages` query binds `m.folder_id = ?1` as a constant and
        // walks `messages_by_folder` directly in `(received_at DESC, id DESC)`
        // order with zero `USE TEMP B-TREE FOR ORDER BY`.
        let mut folder_clauses = vec!["f.selectable = 1".to_owned(), "f.role = 'inbox'".to_owned()];
        let mut folder_values: Vec<Value> = Vec::new();
        if let Some(acct) = account_id {
            folder_clauses.push("f.account_id = ?".to_owned());
            folder_values.push(acct.to_owned().into());
        } else if let Some(allowed) = allowed_accounts {
            let placeholders = vec!["?"; allowed.len()].join(", ");
            folder_clauses.push(format!("f.account_id IN ({placeholders})"));
            for acct in allowed {
                folder_values.push(acct.clone().into());
            }
        }
        let folder_sql = format!(
            "SELECT f.id, f.account_id, f.mailbox_source_id
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             WHERE {}",
            folder_clauses.join(" AND ")
        );
        let mut folder_stmt = self.db.prepare_cached(&folder_sql)?;
        let inbox_folders: Vec<(String, String, String)> = folder_stmt
            .query_map(params_from_iter(folder_values), |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if inbox_folders.is_empty() {
            return Ok(Vec::new());
        }

        // Step 2: scan each inbox folder strictly through `messages_by_folder`.
        let presence = super::messages::QueryTablePresence::load(&self.db)?;
        let mut clauses = vec![
            "m.folder_id = ?1".to_owned(),
            "m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)".to_owned(),
            "m.account_id = ?2".to_owned(),
            "m.mailbox_source_id = ?3".to_owned(),
        ];
        if presence.has_deletions {
            clauses.push(
                "NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)"
                    .to_owned(),
            );
        }
        if presence.has_moves {
            clauses.push(
                "NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)".to_owned(),
            );
        }
        let blocked_expr = presence.blocked_sql("m");
        if presence.has_blocked_senders {
            clauses.push(format!("NOT {blocked_expr}"));
        }
        if !include_archived && presence.has_archives {
            clauses.push(
                "NOT EXISTS (SELECT 1 FROM message_archives r \
                 WHERE r.account_id = m.account_id \
                   AND r.mailbox_source_id = m.mailbox_source_id \
                   AND r.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=m.id))"
                    .to_owned(),
            );
        }
        let sql = format!(
            "SELECT m.id, m.account_id, m.mailbox_source_id, (SELECT archive_key FROM organization_keys WHERE message_id=m.id),
                    m.from_name, m.from_address, m.to_addresses, m.cc_addresses,
                    m.subject, m.has_attachment, m.received_at, m.body_state,
                    {blocked_expr} AS is_blocked
             FROM messages m INDEXED BY messages_by_folder
             WHERE {}
             ORDER BY m.received_at DESC, m.id DESC",
            clauses.join(" AND ")
        );
        let mut stmt = self.db.prepare_cached(&sql)?;
        let mut rows = Vec::new();
        for (folder_id, acct_id, source_id) in &inbox_folders {
            let chunk = stmt
                .query_map(params![folder_id, acct_id, source_id], candidate_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.extend(chunk);
        }
        if inbox_folders.len() > 1 {
            rows.sort_by(|a, b| {
                b.received_at
                    .cmp(&a.received_at)
                    .then_with(|| b.id.cmp(&a.id))
            });
        }
        Ok(rows)
    }

    /// Previews how many existing Inbox messages match a saved or draft rule.
    pub(crate) fn preview_mail_rule(
        &self,
        request: &RunMailRuleRequest,
    ) -> Result<MailRulePreview, AppError> {
        self.preview_mail_rule_scoped(request, None)
    }

    /// Previews how many existing Inbox messages match a saved or draft rule,
    /// optionally restricted to `allowed_accounts` (for AI / scoped tool callers).
    pub(crate) fn preview_mail_rule_scoped(
        &self,
        request: &RunMailRuleRequest,
        allowed_accounts: Option<&[String]>,
    ) -> Result<MailRulePreview, AppError> {
        let backends = self.account_backend_map()?;
        let (stored, _) = self.resolve_manual_rule(request, &backends)?;
        let candidates = self.load_manual_inbox_candidates(
            stored.rule.account_id.as_deref(),
            allowed_accounts,
            request.include_archived,
        )?;
        let mut total_matched: usize = 0;
        let mut samples = Vec::new();
        for msg in candidates {
            if msg.is_blocked || !rule_matches(&msg, &stored.rule) {
                continue;
            }
            total_matched += 1;
            if samples.len() < 5 {
                samples.push(MailRulePreviewSample {
                    id: msg.id,
                    account_id: msg.account_id,
                    from: MailAddress {
                        name: msg.from_name,
                        address: msg.from_address,
                    },
                    subject: msg.subject,
                    received_at: msg.received_at,
                });
            }
        }
        let actionable = total_matched.min(MAX_MANUAL_RULE_BATCH);
        Ok(MailRulePreview {
            total_matched: u32::try_from(total_matched).unwrap_or(u32::MAX),
            actionable_count: u32::try_from(actionable).unwrap_or(u32::MAX),
            capped: total_matched > MAX_MANUAL_RULE_BATCH,
            samples,
        })
    }

    /// Executes one saved or draft rule over up to `MAX_MANUAL_RULE_BATCH` existing Inbox messages.
    #[cfg(test)]
    pub(crate) fn run_mail_rule(
        &mut self,
        request: &RunMailRuleRequest,
        now: DateTime<Utc>,
    ) -> Result<(MailRuleRunOutcome, IncomingRuleEffects), AppError> {
        self.run_mail_rule_scoped_with_policy(
            request,
            None,
            now,
            &crate::settings::ArchivePolicy::default(),
        )
    }

    /// Executes one saved or draft rule over up to `MAX_MANUAL_RULE_BATCH` existing Inbox messages,
    /// optionally restricted to `allowed_accounts`.
    pub(crate) fn run_mail_rule_scoped_with_policy(
        &mut self,
        request: &RunMailRuleRequest,
        allowed_accounts: Option<&[String]>,
        now: DateTime<Utc>,
        archive_policy: &crate::settings::ArchivePolicy,
    ) -> Result<(MailRuleRunOutcome, IncomingRuleEffects), AppError> {
        let backends = self.account_backend_map()?;
        let (stored, saved_rule_id) = self.resolve_manual_rule(request, &backends)?;
        let candidates = self.load_manual_inbox_candidates(
            stored.rule.account_id.as_deref(),
            allowed_accounts,
            request.include_archived,
        )?;
        let mut matched: Vec<RuleCandidateMessage> = Vec::new();
        let mut total_matched = 0usize;
        for msg in candidates {
            if msg.is_blocked || !rule_matches(&msg, &stored.rule) {
                continue;
            }
            total_matched += 1;
            if matched.len() < MAX_MANUAL_RULE_BATCH {
                matched.push(msg);
            }
        }
        let applied_count = matched.len();
        let capped = total_matched > MAX_MANUAL_RULE_BATCH;
        let effects = if matched.is_empty() {
            IncomingRuleEffects::default()
        } else {
            self.execute_rules_for_candidates(
                &matched,
                &[stored],
                saved_rule_id.is_some(),
                now,
                archive_policy,
            )?
        };
        Ok((
            MailRuleRunOutcome {
                matched_count: u32::try_from(total_matched).unwrap_or(u32::MAX),
                applied_count: u32::try_from(applied_count).unwrap_or(u32::MAX),
                capped,
            },
            effects,
        ))
    }

    /// Evaluates enabled incoming rules once per incremental newly arrived INBOX UID
    /// (for IMAP, Graph, and EWS). Already-processed messages in `mail_rule_applied`
    /// are skipped.
    #[cfg(test)]
    pub(crate) fn apply_incoming_rules_to_uids(
        &mut self,
        target: &super::messages::SyncTarget,
        uids: &[u32],
        now: DateTime<Utc>,
    ) -> Result<IncomingRuleEffects, AppError> {
        self.apply_incoming_rules_to_uids_with_policy(
            target,
            uids,
            now,
            &crate::settings::ArchivePolicy::default(),
        )
    }

    pub(crate) fn apply_incoming_rules_to_uids_with_policy(
        &mut self,
        target: &super::messages::SyncTarget,
        uids: &[u32],
        now: DateTime<Utc>,
        archive_policy: &crate::settings::ArchivePolicy,
    ) -> Result<IncomingRuleEffects, AppError> {
        if uids.is_empty() {
            return Ok(IncomingRuleEffects::default());
        }
        let is_inbox: bool = self
            .db
            .prepare_cached("SELECT role = 'inbox' FROM folders WHERE id = ?1")?
            .query_row([&target.folder_id], |row| row.get(0))
            .optional()?
            .unwrap_or(false);
        if !is_inbox {
            return Ok(IncomingRuleEffects::default());
        }
        let backends = self.account_backend_map()?;
        let rules: Vec<StoredRule> = list_stored_rules_in(&self.db, &backends)?
            .into_iter()
            .filter(|item| {
                item.rule.enabled
                    && item
                        .rule
                        .account_id
                        .as_deref()
                        .is_none_or(|acct| acct == target.account_id)
            })
            .collect();
        let has_category_automation: bool = self.db.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM mail_categories
                 WHERE enabled = 1 AND (auto_rule_json IS NOT NULL OR mute_notifications = 1)
             )",
            [],
            |r| r.get(0),
        )?;
        if rules.is_empty() && !has_category_automation {
            return Ok(IncomingRuleEffects::default());
        }

        let mut candidates = Vec::new();
        for uid_chunk in uids.chunks(500) {
            let placeholders = vec!["?"; uid_chunk.len()].join(", ");
            let sql = format!(
                "SELECT m.id, m.account_id, m.mailbox_source_id, (SELECT archive_key FROM organization_keys WHERE message_id=m.id),
                        m.from_name, m.from_address, m.to_addresses, m.cc_addresses,
                        m.subject, m.has_attachment, m.received_at, m.body_state,
                        {} AS is_blocked
                 FROM messages m
                 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                      AND f.mailbox_source_id = m.mailbox_source_id
                 WHERE m.folder_id = ? AND m.uid_validity = ? AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                   AND f.role = 'inbox' AND m.uid IN ({placeholders})
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                   AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                   AND NOT EXISTS (
                       SELECT 1 FROM mail_rule_applied ra
                       WHERE ra.account_id = m.account_id
                         AND ra.mailbox_source_id = m.mailbox_source_id
                         AND ra.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=m.id)
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM confirmed_move_targets v WHERE v.folder_id=m.folder_id
                       AND v.uid_validity=m.uid_validity AND v.uid=m.uid AND v.account_id=m.account_id
                       AND v.mailbox_source_id=m.mailbox_source_id
                   )",
                blocked_sql!()
            );
            let mut values: Vec<Value> = vec![
                Value::Text(target.folder_id.clone()),
                Value::Integer(target.uid_validity.into()),
            ];
            values.extend(uid_chunk.iter().map(|uid| Value::Integer((*uid).into())));
            let mut stmt = self.db.prepare(&sql)?;
            let batch = stmt
                .query_map(params_from_iter(values), candidate_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            candidates.extend(batch);
        }
        self.evaluate_incoming_candidates(&candidates, &rules, now, archive_policy)
    }

    /// Evaluates enabled incoming rules once per incremental newly arrived POP3 message ID.
    pub(crate) fn apply_incoming_rules_to_message_ids_with_policy(
        &mut self,
        account_id: &str,
        message_ids: &[String],
        now: DateTime<Utc>,
        archive_policy: &crate::settings::ArchivePolicy,
    ) -> Result<IncomingRuleEffects, AppError> {
        if message_ids.is_empty() {
            return Ok(IncomingRuleEffects::default());
        }
        let backends = self.account_backend_map()?;
        let rules: Vec<StoredRule> = list_stored_rules_in(&self.db, &backends)?
            .into_iter()
            .filter(|item| {
                item.rule.enabled
                    && item
                        .rule
                        .account_id
                        .as_deref()
                        .is_none_or(|acct| acct == account_id)
            })
            .collect();
        let has_category_automation: bool = self.db.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM mail_categories
                 WHERE enabled = 1 AND (auto_rule_json IS NOT NULL OR mute_notifications = 1)
             )",
            [],
            |r| r.get(0),
        )?;
        if rules.is_empty() && !has_category_automation {
            return Ok(IncomingRuleEffects::default());
        }

        let mut candidates = Vec::new();
        for id_chunk in message_ids.chunks(500) {
            let placeholders = vec!["?"; id_chunk.len()].join(", ");
            let sql = format!(
                "SELECT m.id, m.account_id, m.mailbox_source_id, (SELECT archive_key FROM organization_keys WHERE message_id=m.id),
                        m.from_name, m.from_address, m.to_addresses, m.cc_addresses,
                        m.subject, m.has_attachment, m.received_at, m.body_state,
                        {} AS is_blocked
                 FROM messages m
                 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                      AND f.mailbox_source_id = m.mailbox_source_id
                 WHERE m.account_id = ? AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                   AND f.role = 'inbox' AND m.id IN ({placeholders})
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                   AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                   AND NOT EXISTS (
                       SELECT 1 FROM mail_rule_applied ra
                       WHERE ra.account_id = m.account_id
                         AND ra.mailbox_source_id = m.mailbox_source_id
                         AND ra.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=m.id)
                   )",
                blocked_sql!()
            );
            let mut values: Vec<Value> = vec![Value::Text(account_id.to_owned())];
            values.extend(id_chunk.iter().cloned().map(Value::Text));
            let mut stmt = self.db.prepare(&sql)?;
            let batch = stmt
                .query_map(params_from_iter(values), candidate_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            candidates.extend(batch);
        }
        self.evaluate_incoming_candidates(&candidates, &rules, now, archive_policy)
    }

    fn evaluate_incoming_candidates(
        &mut self,
        candidates: &[RuleCandidateMessage],
        rules: &[StoredRule],
        now: DateTime<Utc>,
        archive_policy: &crate::settings::ArchivePolicy,
    ) -> Result<IncomingRuleEffects, AppError> {
        let mut effects = if candidates.is_empty() {
            IncomingRuleEffects::default()
        } else {
            self.execute_rules_for_candidates(candidates, rules, true, now, archive_policy)?
        };
        effects.notifications.evaluated = Some(
            candidates
                .iter()
                .filter(|msg| msg.addresses_valid)
                .map(|msg| msg.id.clone())
                .collect(),
        );
        Ok(effects)
    }

    fn execute_rules_for_candidates(
        &mut self,
        candidates: &[RuleCandidateMessage],
        rules: &[StoredRule],
        record_hits: bool,
        now: DateTime<Utc>,
        archive_policy: &crate::settings::ArchivePolicy,
    ) -> Result<IncomingRuleEffects, AppError> {
        let stamp = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut effects = IncomingRuleEffects::default();
        let mut affected_accounts: BTreeSet<String> = BTreeSet::new();
        let mut hit_counts: HashMap<String, u32> = HashMap::new();
        let mut category_updates: Vec<(String, String, String, String, MailCategory)> = Vec::new();
        let mut tag_batches: HashMap<Vec<String>, Vec<String>> = HashMap::new();
        let mut read_ids: Vec<String> = Vec::new();
        let mut star_ids: Vec<String> = Vec::new();
        let mut archive_ids: Vec<String> = Vec::new();
        let mut remote_moves: HashMap<String, Vec<String>> = HashMap::new();
        let mut pop3_local_moves: HashMap<String, Vec<(String, Vec<String>)>> = HashMap::new();
        let mut trash_ids: Vec<String> = Vec::new();

        // Mark all evaluated incoming candidates in `mail_rule_applied` first so a later
        // resync or manual move-back never re-triggers automatic rules on them.
        {
            let tx = self.db.transaction()?;
            let mut mark_applied = tx.prepare_cached(
                "INSERT OR IGNORE INTO mail_rule_applied (account_id, mailbox_source_id, archive_key, applied_at)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for msg in candidates {
                mark_applied.execute(params![
                    msg.account_id,
                    msg.mailbox_source_id,
                    msg.archive_key,
                    stamp
                ])?;
            }
            drop(mark_applied);

            let mut server_archive_targets: HashMap<String, Option<String>> = HashMap::new();
            for msg in candidates {
                let merged = merge_rules_for_message(msg, rules);
                if merged.matched_rule_ids.is_empty() {
                    continue;
                }
                if record_hits {
                    for rule_id in &merged.matched_rule_ids {
                        *hit_counts.entry(rule_id.clone()).or_insert(0) += 1;
                    }
                }
                affected_accounts.insert(msg.account_id.clone());
                if effects.affected.email_ids.len() < 500 {
                    effects.affected.email_ids.push(msg.id.clone());
                }
                effects.affected.changed_count = effects.affected.changed_count.saturating_add(1);

                if merged.mute_notification || merged.mark_read {
                    effects.notifications.suppressed.insert(msg.id.clone());
                }
                if let Some(cat) = merged.set_category {
                    category_updates.push((
                        msg.id.clone(),
                        msg.account_id.clone(),
                        msg.mailbox_source_id.clone(),
                        msg.archive_key.clone(),
                        cat,
                    ));
                }
                let merged_tag_ids: Vec<String> = merged.tag_ids.into_iter().collect();
                if !merged_tag_ids.is_empty() {
                    tag_batches
                        .entry(merged_tag_ids.clone())
                        .or_default()
                        .push(msg.id.clone());
                }
                if merged.mark_read {
                    read_ids.push(msg.id.clone());
                }
                if merged.mark_starred {
                    star_ids.push(msg.id.clone());
                }
                if merged.skip_inbox {
                    let server_target = if archive_policy.mode_for(&msg.account_id)
                        == crate::settings::ArchiveMode::Server
                    {
                        if let Some(cached) = server_archive_targets.get(&msg.account_id) {
                            cached.clone()
                        } else {
                            let resolved =
                                Storage::resolve_server_archive_folder_in(&tx, &msg.account_id)?
                                    .map(|(folder_id, _)| folder_id);
                            server_archive_targets.insert(msg.account_id.clone(), resolved.clone());
                            resolved
                        }
                    } else {
                        None
                    };
                    if let Some(target_folder_id) = server_target {
                        remote_moves
                            .entry(target_folder_id)
                            .or_default()
                            .push(msg.id.clone());
                    } else {
                        archive_ids.push(msg.id.clone());
                    }
                }
                match merged.disposition {
                    Some(MergedDisposition::MoveToTrash) => {
                        effects.notifications.suppressed.insert(msg.id.clone());
                        trash_ids.push(msg.id.clone());
                    }
                    Some(MergedDisposition::MoveToFolder {
                        folder_id,
                        is_pop3_local,
                    }) => {
                        if is_pop3_local {
                            if msg.body_state == "ready" {
                                pop3_local_moves
                                    .entry(folder_id)
                                    .or_default()
                                    .push((msg.id.clone(), merged_tag_ids));
                            }
                        } else {
                            remote_moves
                                .entry(folder_id)
                                .or_default()
                                .push(msg.id.clone());
                        }
                    }
                    None => {}
                }
            }

            update_rule_categories(&tx, &category_updates, &stamp)?;
            record_rule_hits(&tx, &hit_counts, &stamp)?;
            if record_hits {
                let auto_candidates: Vec<super::categories::AutoRuleCandidate> = candidates
                    .iter()
                    .map(|m| super::categories::AutoRuleCandidate {
                        account_id: m.account_id.clone(),
                        mailbox_source_id: m.mailbox_source_id.clone(),
                        archive_key: m.archive_key.clone(),
                        from_address: m.from_address.clone(),
                        subject: m.subject.clone(),
                        is_blocked: m.is_blocked,
                    })
                    .collect();
                let auto_applied = super::categories::apply_category_auto_rules_in_tx(
                    &tx,
                    &auto_candidates,
                    &stamp,
                    &mut effects.notifications,
                )?;
                if auto_applied > 0 {
                    for m in candidates {
                        affected_accounts.insert(m.account_id.clone());
                    }
                }
            }
            tx.commit()?;
        }

        // Suppress OS notifications for newly arrived messages whose effective category is muted.
        if record_hits {
            let ids = candidates
                .iter()
                .filter(|m| !m.is_blocked)
                .map(|m| m.id.as_str());
            self.check_category_mutes(ids, &mut effects.notifications);
        }

        // Apply tags (reusing `set_email_tags` so archive_key & overlapping Gmail siblings work).
        for (add_tag_ids, email_ids) in tag_batches {
            if email_ids.is_empty() {
                continue;
            }
            for chunk in email_ids.chunks(crate::mail::MAX_TAG_BATCH) {
                match self.set_email_tags(
                    &SetEmailTagsRequest {
                        undo_version: None,
                        email_ids: chunk.to_vec(),
                        add_tag_ids: add_tag_ids.clone(),
                        remove_tag_ids: Vec::new(),
                    },
                    true,
                ) {
                    Ok(changed) => effects.tags_changed |= changed.outcome.changed_count > 0,
                    Err(_) => effects
                        .notifications
                        .unverified
                        .extend(chunk.iter().cloned()),
                }
            }
        }

        // Apply read & starred flags (before moves/deletions so messages remain present).
        if !read_ids.is_empty() {
            let outcome = self.set_messages_flags(&read_ids, Some(true), None)?;
            effects.wake_accounts.extend(outcome.wake);
        }
        if !star_ids.is_empty() {
            let outcome = self.set_messages_flags(&star_ids, None, Some(true))?;
            effects.wake_accounts.extend(outcome.wake);
        }

        // Apply local skip-inbox archive.
        if !archive_ids.is_empty() {
            let local_policy = crate::settings::ArchivePolicy::default();
            for chunk in archive_ids.chunks(500) {
                let archived = self.change_archive_with_policy(
                    chunk,
                    true,
                    true,
                    false,
                    &local_policy,
                    now,
                    Duration::zero(),
                );
                if archived.is_err() {
                    effects
                        .notifications
                        .unverified
                        .extend(chunk.iter().cloned());
                }
            }
        }

        // Apply remote server folder moves (`Duration::ZERO` — immediate write-back).
        for (folder_id, ids) in remote_moves {
            for chunk in ids.chunks(500) {
                if let Ok(scheduled) =
                    self.schedule_move(chunk, &folder_id, MoveMode::Partial, now, Duration::zero())
                {
                    effects.wake_accounts.insert(scheduled.account_id);
                } else {
                    effects
                        .notifications
                        .unverified
                        .extend(chunk.iter().cloned());
                }
            }
        }

        // Apply POP3 -> Local Container folder moves individually so one partial body
        // never aborts other messages, and carry tags over to the newly copied local message.
        for (folder_id, items) in pop3_local_moves {
            let local_account_id: Option<String> = self
                .db
                .query_row(
                    "SELECT account_id FROM folders WHERE id = ?1",
                    [&folder_id],
                    |row| row.get(0),
                )
                .optional()?;
            for (msg_id, msg_tags) in items {
                let single = [msg_id];
                if let Ok(source) = self
                    .body_identity(&single[0])
                    .and_then(|id| self.prepare_local_source(id))
                    && let Ok(batch) = self.commit_local_copies(
                        &folder_id,
                        std::slice::from_ref(&source),
                        false,
                        || false,
                    )
                    && let Some(copy) = batch.ids.first()
                {
                    if let Some(local_acct) = local_account_id.as_ref() {
                        affected_accounts.insert(local_acct.clone());
                    }
                    if !msg_tags.is_empty()
                        && let Ok(changed) = self.set_email_tags(
                            &SetEmailTagsRequest {
                                undo_version: None,
                                email_ids: batch.ids.clone(),
                                add_tag_ids: msg_tags,
                                remove_tag_ids: Vec::new(),
                            },
                            true,
                        )
                        && changed.outcome.changed_count > 0
                    {
                        effects.tags_changed = true;
                    }
                    if source.verify_copy(self, &folder_id, copy).is_ok()
                        && let Ok(scheduled) = self.schedule_checked_deletion(
                            &single,
                            false,
                            false,
                            false,
                            (now, Duration::zero()),
                            Some(super::local::SavedCopies {
                                sources: std::slice::from_ref(&source),
                                copies: &batch.ids,
                                target: &folder_id,
                                cancelled: &|| false,
                            }),
                        )
                    {
                        effects.wake_accounts.extend(scheduled.account_ids);
                    } else {
                        effects.notifications.unverified.insert(single[0].clone());
                    }
                } else {
                    effects.notifications.unverified.insert(single[0].clone());
                }
            }
        }

        // Apply recoverable move-to-Trash deletions (never permanent!).
        if !trash_ids.is_empty() {
            for chunk in trash_ids.chunks(500) {
                if let Ok(scheduled) = self.schedule_deletion_with_mark_read(
                    chunk,
                    false,
                    true,
                    false,
                    now,
                    Duration::zero(),
                ) {
                    effects.wake_accounts.extend(scheduled.account_ids);
                }
            }
        }

        effects.affected.account_ids = affected_accounts.into_iter().collect();
        Ok(effects)
    }

    /// Exports all stored rules for E2EE sync & `.mailxbak` backup (excluding local-only
    /// `hit_count`, `last_hit_at`, and non-portable local-container folder IDs).
    pub(crate) fn export_synced_mail_rules(
        &self,
    ) -> Result<Vec<crate::storage::e2ee_sync::SyncedMailRulePayload>, AppError> {
        let backends = self.account_backend_map()?;
        let stored = list_stored_rules_in(&self.db, &backends)?;
        Ok(stored
            .into_iter()
            .map(|item| {
                let rule = item.rule;
                crate::storage::e2ee_sync::SyncedMailRulePayload {
                    id: rule.id,
                    name: rule.name,
                    enabled: rule.enabled,
                    sort_order: rule.sort_order,
                    account_id: rule.account_id,
                    match_mode: rule.match_mode,
                    conditions: rule.conditions,
                    tag_ids: rule.actions.tag_ids,
                    skip_inbox: rule.actions.skip_inbox,
                    move_to_folder_remote_name: item.move_to_folder_remote_name,
                    mark_read: rule.actions.mark_read,
                    mark_starred: rule.actions.mark_starred,
                    mute_notification: rule.actions.mute_notification,
                    move_to_trash: rule.actions.move_to_trash,
                    set_category: rule.actions.set_category,
                    stop_processing: rule.stop_processing,
                    created_at: rule.created_at,
                    updated_at: rule.updated_at,
                }
            })
            .collect())
    }
}

pub(crate) fn validate_synced_mail_rule(
    payload: &crate::storage::e2ee_sync::SyncedMailRulePayload,
) -> Result<(String, String, Vec<MailRuleCondition>), AppError> {
    let id = parse_canonical_uuid(&payload.id, "id")?;
    let name = validate_name(&payload.name)?;
    let conditions = validate_conditions(&payload.conditions)?;
    Ok((id, name, conditions))
}

impl Storage {
    /// Applies one synced incoming mail rule from E2EE sync or `.mailxbak` backup,
    /// preserving local `hit_count` / `last_hit_at` and resolving remote folders via
    /// `(account_id, remote_name)`.
    pub(crate) fn apply_synced_mail_rule(
        &mut self,
        payload: &crate::storage::e2ee_sync::SyncedMailRulePayload,
    ) -> Result<(), AppError> {
        let (id, name, conditions) = validate_synced_mail_rule(payload)?;
        let conditions_json =
            serde_json::to_string(&conditions).map_err(|_| AppError::new(ErrorCode::Internal))?;

        let backends = self.account_backend_map()?;
        if let Some(acct_id) = payload.account_id.as_deref() {
            match backends.get(acct_id) {
                None => return Err(AppError::new(ErrorCode::NotFound)),
                Some(dispatch) if dispatch.backend == MailBackend::Local => {
                    return Err(AppError::validation("accountId"));
                }
                Some(_) => {}
            }
        }

        let move_to_folder_remote_name = if payload.move_to_trash || payload.account_id.is_none() {
            None
        } else {
            payload
                .move_to_folder_remote_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let resolved_folder_id = match (
            payload.account_id.as_deref(),
            move_to_folder_remote_name.as_deref(),
        ) {
            (Some(acct_id), Some(remote_name)) => {
                resolve_remote_folder_id(&self.db, acct_id, remote_name)?
            }
            _ => None,
        };
        let set_category = payload.set_category.as_ref().map(MailCategory::as_db_str);

        let tx = self.db.transaction()?;
        // Keep only tags that exist locally (MAIL_TAG applies before MAIL_RULE).
        let mut valid_tags = Vec::new();
        let mut seen = HashSet::new();
        for raw_tag in &payload.tag_ids {
            if let Ok(tag_id) = parse_canonical_uuid(raw_tag, "tagId")
                && seen.insert(tag_id.clone())
            {
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM mail_tags WHERE id = ?1)",
                    [&tag_id],
                    |row| row.get(0),
                )?;
                if exists {
                    valid_tags.push(tag_id);
                }
            }
        }
        tx.execute(
            "INSERT INTO mail_rules (
                id, name, enabled, sort_order, account_id, match_mode, conditions_json,
                skip_inbox, move_to_folder_id, move_to_folder_remote_name,
                mark_read, mark_starred, mute_notification, move_to_trash,
                set_category, stop_processing, hit_count, last_hit_at, created_at, updated_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10,
                ?11, ?12, ?13, ?14,
                ?15, ?16, 0, NULL, ?17, ?18
             )
             ON CONFLICT (id) DO UPDATE SET
                name = excluded.name,
                enabled = excluded.enabled,
                sort_order = excluded.sort_order,
                account_id = excluded.account_id,
                match_mode = excluded.match_mode,
                conditions_json = excluded.conditions_json,
                skip_inbox = excluded.skip_inbox,
                move_to_folder_id = CASE
                    WHEN excluded.move_to_trash = 1 THEN NULL
                    WHEN excluded.move_to_folder_remote_name IS NOT NULL THEN excluded.move_to_folder_id
                    WHEN mail_rules.move_to_folder_remote_name IS NULL AND mail_rules.account_id IS excluded.account_id THEN mail_rules.move_to_folder_id
                    ELSE NULL
                END,
                move_to_folder_remote_name = excluded.move_to_folder_remote_name,
                mark_read = excluded.mark_read,
                mark_starred = excluded.mark_starred,
                mute_notification = excluded.mute_notification,
                move_to_trash = excluded.move_to_trash,
                set_category = excluded.set_category,
                stop_processing = excluded.stop_processing,
                updated_at = excluded.updated_at",
            params![
                id,
                name,
                payload.enabled,
                payload.sort_order,
                payload.account_id,
                payload.match_mode.as_db_str(),
                conditions_json,
                payload.skip_inbox,
                resolved_folder_id,
                move_to_folder_remote_name,
                payload.mark_read,
                payload.mark_starred,
                payload.mute_notification,
                payload.move_to_trash,
                set_category,
                payload.stop_processing,
                payload.created_at,
                payload.updated_at,
            ],
        )?;
        tx.execute("DELETE FROM mail_rule_tags WHERE rule_id = ?1", [&id])?;
        if !valid_tags.is_empty() {
            let mut insert_tag =
                tx.prepare_cached("INSERT INTO mail_rule_tags (rule_id, tag_id) VALUES (?1, ?2)")?;
            for tag_id in &valid_tags {
                insert_tag.execute(params![id, tag_id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn delete_synced_mail_rule(&self, id: &str) -> Result<(), AppError> {
        self.db
            .execute("DELETE FROM mail_rules WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Recomputes whether a cached message belongs in the Focused Inbox main list
    /// (honoring overrides, rules, sender rules, auto-rules, and `fold_in_focused`).
    /// Returns `None` when `message_id` is not persisted in `messages`.
    pub(crate) fn try_is_message_in_main_list(&self, message_id: &str) -> Option<bool> {
        let code_cutoff = super::messages::verification_code_cutoff();
        let sql = format!(
            "SELECT {}
             FROM messages m
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                  AND f.mailbox_source_id = m.mailbox_source_id
             WHERE m.id = ?2 AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)",
            super::messages::in_main_list_sql!()
        );
        self.db
            .query_row(&sql, params![code_cutoff, message_id], |row| {
                row.get::<_, bool>(0)
            })
            .optional()
            .ok()
            .flatten()
    }

    pub(crate) fn is_message_in_main_list(&self, message_id: &str) -> bool {
        self.try_is_message_in_main_list(message_id).unwrap_or(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::AccountService;
    use crate::mail::{CreateMailTagRequest, FolderRole, MailCategory, SenderRuleState};
    use crate::secrets::test_support::MemorySecrets;
    use crate::storage::e2ee_sync::SyncedMailTagPayload;
    use crate::storage::messages::SyncTarget;
    use crate::sync::folders::FolderRecord;
    use crate::sync::headers::MessageRecord;
    use serde_json::json;
    use std::sync::Arc;
    use tempfile::TempDir;

    fn test_service() -> (TempDir, AccountService, String, String, String) {
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let account = service
            .create(
                serde_json::from_value(json!({
                    "requestId": Uuid::new_v4().to_string(),
                    "config": {
                        "emailAddress": "me@example.test",
                        "displayName": "Work",
                        "providerId": "custom",
                        "imap": { "host": "imap.example.test", "port": 993, "tls": "implicit", "username": "me@example.test" },
                        "smtp": { "host": "smtp.example.test", "port": 465, "tls": "implicit", "username": "me@example.test" },
                        "authentication": { "kind": "password", "mode": "shared", "password": { "action": "replace", "value": "secret" } },
                        "route": { "kind": "direct" }
                    }
                }))
                .unwrap(),
            )
            .unwrap();
        let source_id = service
            .sync_identity(&account.id)
            .unwrap()
            .mailbox_source_id;
        service
            .storage_mut()
            .replace_folders(
                &account.id,
                &source_id,
                &[
                    FolderRecord {
                        remote_name: "INBOX".into(),
                        parent_remote_name: None,
                        name: "INBOX".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Inbox,
                        selectable: true,
                        attributes: vec![],
                        status: None,
                    },
                    FolderRecord {
                        remote_name: "Receipts".into(),
                        parent_remote_name: None,
                        name: "Receipts".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Other,
                        selectable: true,
                        attributes: vec![],
                        status: None,
                    },
                    FolderRecord {
                        remote_name: "Trash".into(),
                        parent_remote_name: None,
                        name: "Trash".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Trash,
                        selectable: true,
                        attributes: vec!["\\Trash".into()],
                        status: None,
                    },
                ],
                "2026-10-01T00:00:00.000Z",
            )
            .unwrap();
        let folders = service.all_folders().unwrap();
        let inbox_id = folders
            .iter()
            .find(|f| f.role == FolderRole::Inbox)
            .unwrap()
            .id
            .clone();
        let receipts_id = folders
            .iter()
            .find(|f| f.name == "Receipts")
            .unwrap()
            .id
            .clone();
        (dir, service, account.id, inbox_id, receipts_id)
    }

    fn make_record(
        uid: u32,
        from: &str,
        to: &str,
        subject: &str,
        has_attachment: bool,
    ) -> MessageRecord {
        MessageRecord {
            uid,
            message_id_header: Some(format!("msg-{uid}@example.test")),
            original_message_id: None,
            provider_identity: None,
            sent_identity_policy: "default:v2",
            in_reply_to: None,
            references_header: None,
            subject: subject.into(),
            from_name: Some("Billing Bot".into()),
            from_address: from.into(),
            to_addresses: vec![MailAddress {
                name: Some("Alias".into()),
                address: to.into(),
            }],
            cc_addresses: vec![],
            reply_to_addresses: vec![],
            received_at: format!("2026-10-18T10:{:02}:00.000Z", uid % 60),
            sent_at: None,
            size: Some(1024),
            is_read: false,
            is_flagged: false,
            flags: vec![],
            has_attachment,
            detected_category: MailCategory::notifications(),
            is_code_candidate: false,
            list_unsubscribe: None,
        }
    }

    #[test]
    fn incoming_notification_evidence_requires_fresh_rule_evaluation() {
        let (_dir, mut service, account_id, inbox_id, _receipts_id) = test_service();
        let source_id = service
            .sync_identity(&account_id)
            .unwrap()
            .mailbox_source_id;
        let target = SyncTarget {
            account_id: account_id.clone(),
            mailbox_source_id: source_id,
            folder_id: inbox_id,
            uid_validity: 1,
        };
        service
            .storage_mut()
            .ensure_generation(&target, "2026-09-01T00:00:00.000Z")
            .unwrap();
        use crate::events::{NewMailEvidence, NotificationChecks};
        let storage = service.storage_mut();
        storage
            .upsert_mail_rule(&UpsertMailRuleRequest {
                id: None,
                name: "Mute invoices".into(),
                enabled: true,
                account_id: None,
                match_mode: MailRuleMatchMode::All,
                conditions: vec![MailRuleCondition::Recipient {
                    op: MailRuleTextOp::Contains,
                    values: vec!["finance@example.test".into()],
                }],
                actions: MailRuleActions {
                    mute_notification: true,
                    ..Default::default()
                },
                stop_processing: true,
                keep_unresolved_folder: false,
            })
            .unwrap();
        let record = |uid, to| make_record(uid, "a@example.test", to, "notice", false);
        storage
            .store_message_batch(&target, &[record(1, "finance@example.test")], 1)
            .unwrap();
        let first = storage
            .apply_incoming_rules_to_uids(&target, &[1], Utc::now())
            .unwrap();
        assert_eq!(first.notifications.suppressed.len(), 1);
        // The same Message-ID alone does not identify an already evaluated message.
        let mut same_header = record(2, "finance@example.test");
        same_header.message_id_header = Some("msg-1@example.test".into());
        storage
            .store_message_batch(
                &target,
                &[
                    same_header,
                    record(3, "other@example.test"),
                    record(4, "finance@example.test"),
                ],
                4,
            )
            .unwrap();
        let arrivals = storage.new_arrivals(&target, &[2, 3, 4], "").unwrap();
        assert_eq!(arrivals.len(), 3);
        let id = |uid| {
            storage
                .db
                .query_row("SELECT id FROM messages WHERE uid = ?1", [uid], |r| {
                    r.get::<_, String>(0)
                })
                .unwrap()
        };
        let (second, fresh, damaged) = (id(2), id(3), id(4));
        storage
            .db
            .execute(
                "UPDATE messages SET to_addresses = 'broken' WHERE uid = 4",
                [],
            )
            .unwrap();
        let verified = |checks: &NotificationChecks, id: &str| {
            NewMailEvidence {
                mailbox_source_id: &target.mailbox_source_id,
                checks,
            }
            .is_verified(id)
        };
        let evaluated = storage
            .apply_incoming_rules_to_uids(&target, &[2], Utc::now())
            .unwrap();
        assert!(verified(&evaluated.notifications, &second));
        assert!(evaluated.notifications.suppressed.contains(&second));

        // Neither lookup path may reuse evidence from a previous evaluation.
        let empty = storage
            .apply_incoming_rules_to_message_ids_with_policy(
                &target.account_id,
                std::slice::from_ref(&second),
                Utc::now(),
                &crate::settings::ArchivePolicy::default(),
            )
            .unwrap();
        assert!(!verified(&empty.notifications, &second));
        let mixed = storage
            .apply_incoming_rules_to_uids(&target, &[2, 3, 4], Utc::now())
            .unwrap();
        assert!(mixed.notifications.suppressed.is_empty());
        let mut merged = NotificationChecks::default();
        merged.merge_batch(mixed.notifications, &arrivals);
        assert!(!verified(&merged, &second));
        assert!(verified(&merged, &fresh));
        assert!(!verified(&merged, &damaged));
        assert_eq!(storage.list_mail_rules().unwrap()[0].hit_count, 2);
        storage.db.execute("UPDATE mail_categories SET auto_rule_json = 'broken', enabled = 1 WHERE id = 'newsletters'", []).unwrap();
        storage
            .store_message_batch(&target, &[record(5, "other@example.test")], 5)
            .unwrap();
        let effects = storage
            .apply_incoming_rules_to_uids(&target, &[5], Utc::now())
            .unwrap();
        assert!(effects.notifications.incomplete);
    }

    #[test]
    fn multi_chip_matching_and_catch_all_recipient_work() {
        let (_dir, mut service, account_id, inbox_id, _receipts_id) = test_service();
        let source_id = service
            .sync_identity(&account_id)
            .unwrap()
            .mailbox_source_id;
        let target = SyncTarget {
            account_id: account_id.clone(),
            mailbox_source_id: source_id,
            folder_id: inbox_id,
            uid_validity: 1,
        };
        service
            .storage_mut()
            .ensure_generation(&target, "2026-09-01T00:00:00.000Z")
            .unwrap();
        let tag = service
            .create_mail_tag(&CreateMailTagRequest {
                name: "财务".into(),
                color: "#2563eb".into(),
            })
            .unwrap();

        let rule = service
            .storage_mut()
            .upsert_mail_rule(&UpsertMailRuleRequest {
                id: None,
                name: "Catch-all 财务发票".into(),
                enabled: true,
                account_id: None,
                match_mode: MailRuleMatchMode::All,
                conditions: vec![
                    MailRuleCondition::Recipient {
                        op: MailRuleTextOp::Contains,
                        values: vec!["finance@mydomain.test".into()],
                    },
                    MailRuleCondition::Subject {
                        op: MailRuleTextOp::Contains,
                        values: vec!["发票".into(), "Invoice".into()],
                    },
                ],
                actions: MailRuleActions {
                    tag_ids: vec![tag.id.clone()],
                    skip_inbox: true,
                    mute_notification: true,
                    ..Default::default()
                },
                stop_processing: true,
                keep_unresolved_folder: false,
            })
            .unwrap();

        service
            .storage_mut()
            .store_message_batch(
                &target,
                &[
                    make_record(
                        1,
                        "billing@aws.com",
                        "finance@mydomain.test",
                        "10月 Invoice 账单",
                        true,
                    ),
                    make_record(
                        2,
                        "billing@aws.com",
                        "finance@mydomain.test",
                        "普通通知",
                        false,
                    ),
                    make_record(
                        3,
                        "billing@aws.com",
                        "other@mydomain.test",
                        "电子发票",
                        true,
                    ),
                ],
                3,
            )
            .unwrap();

        let effects = service
            .storage_mut()
            .apply_incoming_rules_to_uids(&target, &[1, 2, 3], Utc::now())
            .unwrap();
        assert_eq!(effects.notifications.suppressed.len(), 1);
        assert!(effects.tags_changed);

        let updated = service.storage().list_mail_rules().unwrap();
        assert_eq!(updated[0].id, rule.id);
        assert_eq!(updated[0].hit_count, 1);
        assert!(updated[0].last_hit_at.is_some());

        // Second invocation on the same UIDs must be idempotent via `mail_rule_applied`.
        let second = service
            .storage_mut()
            .apply_incoming_rules_to_uids(&target, &[1, 2, 3], Utc::now())
            .unwrap();
        assert!(second.notifications.suppressed.is_empty());
        assert_eq!(service.storage().list_mail_rules().unwrap()[0].hit_count, 1);
    }

    #[test]
    fn blocked_sender_short_circuits_and_priority_cascade_resolves_conflicts() {
        let (_dir, mut service, account_id, inbox_id, receipts_id) = test_service();
        let source_id = service
            .sync_identity(&account_id)
            .unwrap()
            .mailbox_source_id;
        let target = SyncTarget {
            account_id: account_id.clone(),
            mailbox_source_id: source_id,
            folder_id: inbox_id,
            uid_validity: 1,
        };
        service
            .storage_mut()
            .ensure_generation(&target, "2026-09-01T00:00:00.000Z")
            .unwrap();
        service
            .storage_mut()
            .set_sender_rule(
                "spam@evil.test",
                SenderRuleState {
                    is_priority: false,
                    is_blocked: true,
                    category_override: None,
                    show_in_main_list: false,
                },
            )
            .unwrap();
        let tag_a = service
            .create_mail_tag(&CreateMailTagRequest {
                name: "TagA".into(),
                color: "#2563eb".into(),
            })
            .unwrap();
        let tag_b = service
            .create_mail_tag(&CreateMailTagRequest {
                name: "TagB".into(),
                color: "#16a34a".into(),
            })
            .unwrap();

        // Rule 1: stacks TagA, elevates category to Personal, does NOT stop.
        service
            .storage_mut()
            .upsert_mail_rule(&UpsertMailRuleRequest {
                id: None,
                name: "Rule 1".into(),
                enabled: true,
                account_id: Some(account_id.clone()),
                match_mode: MailRuleMatchMode::All,
                conditions: vec![MailRuleCondition::From {
                    op: MailRuleTextOp::DomainEquals,
                    values: vec!["@shop.test".into(), "evil.test".into()],
                }],
                actions: MailRuleActions {
                    tag_ids: vec![tag_a.id.clone()],
                    set_category: Some(MailCategory::personal()),
                    ..Default::default()
                },
                stop_processing: false,
                keep_unresolved_folder: false,
            })
            .unwrap();

        // Rule 2: adds TagB, tries to set Newsletters (must lose to Rule 1's Personal), moves to Receipts, stops.
        service
            .storage_mut()
            .upsert_mail_rule(&UpsertMailRuleRequest {
                id: None,
                name: "Rule 2".into(),
                enabled: true,
                account_id: Some(account_id.clone()),
                match_mode: MailRuleMatchMode::All,
                conditions: vec![MailRuleCondition::Subject {
                    op: MailRuleTextOp::Contains,
                    values: vec!["订单".into()],
                }],
                actions: MailRuleActions {
                    tag_ids: vec![tag_b.id.clone()],
                    set_category: Some(MailCategory::newsletters()),
                    move_to_folder_id: Some(receipts_id.clone()),
                    ..Default::default()
                },
                stop_processing: true,
                keep_unresolved_folder: false,
            })
            .unwrap();

        // Rule 3: tries to trash (must be stopped by Rule 2).
        service
            .storage_mut()
            .upsert_mail_rule(&UpsertMailRuleRequest {
                id: None,
                name: "Rule 3".into(),
                enabled: true,
                account_id: None,
                match_mode: MailRuleMatchMode::All,
                conditions: vec![MailRuleCondition::Subject {
                    op: MailRuleTextOp::Contains,
                    values: vec!["订单".into()],
                }],
                actions: MailRuleActions {
                    move_to_trash: true,
                    ..Default::default()
                },
                stop_processing: true,
                keep_unresolved_folder: false,
            })
            .unwrap();

        service
            .storage_mut()
            .store_message_batch(
                &target,
                &[
                    make_record(
                        10,
                        "noreply@shop.test",
                        "me@example.test",
                        "订单已取消",
                        false,
                    ),
                    make_record(11, "spam@evil.test", "me@example.test", "订单诈骗", false),
                ],
                11,
            )
            .unwrap();

        let effects = service
            .storage_mut()
            .apply_incoming_rules_to_uids(&target, &[10, 11], Utc::now())
            .unwrap();
        assert!(effects.wake_accounts.contains(&account_id));
        assert!(effects.tags_changed);

        // Rule 1 + Rule 2 matched UID 10 only; blocked UID 11 matched nothing; Rule 3 stopped.
        let rules = service.storage().list_mail_rules().unwrap();
        assert_eq!(rules[0].hit_count, 1);
        assert_eq!(rules[1].hit_count, 1);
        assert_eq!(rules[2].hit_count, 0);

        // UID 10 got rule_category = 'personal' (Rule 1 won over Rule 2).
        let rule_cat: Option<String> = service
            .storage()
            .db
            .query_row(
                "SELECT rule_category FROM messages WHERE uid = 10",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rule_cat.as_deref(), Some("personal"));
    }

    #[test]
    fn manual_preview_and_run_respect_archive_filter_and_validation() {
        let (_dir, mut service, account_id, inbox_id, _receipts_id) = test_service();
        let source_id = service
            .sync_identity(&account_id)
            .unwrap()
            .mailbox_source_id;
        let target = SyncTarget {
            account_id: account_id.clone(),
            mailbox_source_id: source_id,
            folder_id: inbox_id,
            uid_validity: 1,
        };
        service
            .storage_mut()
            .ensure_generation(&target, "2026-09-01T00:00:00.000Z")
            .unwrap();
        service
            .storage_mut()
            .store_message_batch(
                &target,
                &[
                    make_record(
                        1,
                        "ci@github.com",
                        "me@example.test",
                        "[CI] build failed",
                        false,
                    ),
                    make_record(
                        2,
                        "ci@github.com",
                        "me@example.test",
                        "[CI] build passed",
                        false,
                    ),
                ],
                2,
            )
            .unwrap();
        let archived_id: String = service
            .storage()
            .db
            .query_row("SELECT id FROM messages WHERE uid = 2", [], |r| r.get(0))
            .unwrap();
        service
            .storage_mut()
            .archive_messages(&[archived_id])
            .unwrap();

        let draft = UpsertMailRuleRequest {
            id: None,
            name: "CI".into(),
            enabled: true,
            account_id: None,
            match_mode: MailRuleMatchMode::All,
            conditions: vec![MailRuleCondition::Subject {
                op: MailRuleTextOp::StartsWith,
                values: vec!["[ci]".into()],
            }],
            actions: MailRuleActions {
                mark_read: true,
                ..Default::default()
            },
            stop_processing: false,
            keep_unresolved_folder: false,
        };

        // Without include_archived: only UID 1 matches.
        let p1 = service
            .storage()
            .preview_mail_rule(&RunMailRuleRequest {
                rule_id: None,
                draft: Some(draft.clone()),
                include_archived: false,
            })
            .unwrap();
        assert_eq!(p1.total_matched, 1);
        assert_eq!(p1.samples.len(), 1);

        // With include_archived: both UID 1 and UID 2 match.
        let p2 = service
            .storage()
            .preview_mail_rule(&RunMailRuleRequest {
                rule_id: None,
                draft: Some(draft.clone()),
                include_archived: true,
            })
            .unwrap();
        assert_eq!(p2.total_matched, 2);

        let (outcome, _) = service
            .storage_mut()
            .run_mail_rule(
                &RunMailRuleRequest {
                    rule_id: None,
                    draft: Some(draft),
                    include_archived: false,
                },
                Utc::now(),
            )
            .unwrap();
        assert_eq!(outcome.applied_count, 1);
        assert!(!outcome.capped);
    }

    #[test]
    fn e2ee_sync_round_trip_resolves_folders_lazily_and_preserves_hits_and_tags() {
        let (_dir, mut service, account_id, _inbox_id, receipts_id) = test_service();
        let source_id = service
            .sync_identity(&account_id)
            .unwrap()
            .mailbox_source_id;
        let local_tag = service
            .create_mail_tag(&CreateMailTagRequest {
                name: "Invoices".into(),
                color: "#2563eb".into(),
            })
            .unwrap();

        let created = service
            .storage_mut()
            .upsert_mail_rule(&UpsertMailRuleRequest {
                id: None,
                name: "Sync Rule".into(),
                enabled: true,
                account_id: Some(account_id.clone()),
                match_mode: MailRuleMatchMode::All,
                conditions: vec![MailRuleCondition::Subject {
                    op: MailRuleTextOp::Contains,
                    values: vec!["Receipt".into()],
                }],
                actions: MailRuleActions {
                    tag_ids: vec![local_tag.id.clone()],
                    move_to_folder_id: Some(receipts_id.clone()),
                    ..Default::default()
                },
                stop_processing: true,
                keep_unresolved_folder: false,
            })
            .unwrap();

        // Simulate local hits before remote update arrives.
        service
            .storage()
            .db
            .execute(
                "UPDATE mail_rules SET hit_count = 7, last_hit_at = '2026-10-18T12:00:00.000Z' WHERE id = ?1",
                [&created.id],
            )
            .unwrap();

        let exported = service.storage().export_synced_mail_rules().unwrap();
        assert_eq!(exported.len(), 1);
        assert_eq!(
            exported[0].move_to_folder_remote_name.as_deref(),
            Some("Receipts")
        );

        // Apply remote duplicate tag with same name -> local rule tag reference must migrate.
        let remote_tag_id = Uuid::new_v4().to_string();
        service
            .storage_mut()
            .apply_synced_mail_tag(
                &SyncedMailTagPayload {
                    id: remote_tag_id.clone(),
                    name: "invoices".into(),
                    color: "#16a34a".into(),
                    sort_order: 0,
                },
                "2026-10-18T12:05:00.000Z",
            )
            .unwrap();
        let after_tag_merge = service.storage().list_mail_rules().unwrap();
        assert_eq!(
            after_tag_merge[0].actions.tag_ids,
            vec![remote_tag_id.clone()]
        );

        // Apply remote rule update with updated name & folder name not yet in `folders`:
        // hit_count / last_hit_at must be preserved, and folder resolves lazily once LIST arrives.
        let mut remote_payload = exported[0].clone();
        remote_payload.name = "Sync Rule Renamed".into();
        remote_payload.tag_ids = vec![remote_tag_id.clone()];
        remote_payload.move_to_folder_remote_name = Some("Archive2026".into());
        service
            .storage_mut()
            .apply_synced_mail_rule(&remote_payload)
            .unwrap();

        let before_list = service.storage().list_mail_rules().unwrap();
        assert_eq!(before_list[0].name, "Sync Rule Renamed");
        assert_eq!(before_list[0].hit_count, 7);
        assert_eq!(
            before_list[0].last_hit_at.as_deref(),
            Some("2026-10-18T12:00:00.000Z")
        );
        assert!(before_list[0].actions.move_to_folder_id.is_none());
        assert_eq!(
            before_list[0].unresolved_folder_name.as_deref(),
            Some("Archive2026")
        );

        // Toggling a synced rule with an unresolved folder preserves `move_to_folder_remote_name`.
        service
            .storage_mut()
            .upsert_mail_rule(&UpsertMailRuleRequest {
                id: Some(before_list[0].id.clone()),
                name: before_list[0].name.clone(),
                enabled: false,
                account_id: before_list[0].account_id.clone(),
                match_mode: before_list[0].match_mode,
                conditions: before_list[0].conditions.clone(),
                actions: before_list[0].actions.clone(),
                stop_processing: before_list[0].stop_processing,
                keep_unresolved_folder: true,
            })
            .unwrap();
        let after_toggle = service.storage().list_mail_rules().unwrap();
        assert!(!after_toggle[0].enabled);
        assert_eq!(
            after_toggle[0].unresolved_folder_name.as_deref(),
            Some("Archive2026")
        );

        // Once folder LIST syncs `Archive2026`, listing rules lazily resolves `move_to_folder_id`!
        service
            .storage_mut()
            .replace_folders(
                &account_id,
                &source_id,
                &[
                    FolderRecord {
                        remote_name: "INBOX".into(),
                        parent_remote_name: None,
                        name: "INBOX".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Inbox,
                        selectable: true,
                        attributes: vec![],
                        status: None,
                    },
                    FolderRecord {
                        remote_name: "Archive2026".into(),
                        parent_remote_name: None,
                        name: "Archive2026".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Other,
                        selectable: true,
                        attributes: vec![],
                        status: None,
                    },
                ],
                "2026-10-18T12:10:00.000Z",
            )
            .unwrap();
        let after_list = service.storage().list_mail_rules().unwrap();
        assert!(after_list[0].actions.move_to_folder_id.is_some());
        assert!(after_list[0].unresolved_folder_name.is_none());
    }

    #[test]
    fn skip_inbox_rule_routes_to_server_archive_when_archive_mode_is_server() {
        let (_dir, mut service, account_id, _inbox_id, _receipts_id) = test_service();
        let source_id = service
            .sync_identity(&account_id)
            .unwrap()
            .mailbox_source_id;
        service
            .storage_mut()
            .replace_folders(
                &account_id,
                &source_id,
                &[
                    FolderRecord {
                        remote_name: "INBOX".into(),
                        parent_remote_name: None,
                        name: "INBOX".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Inbox,
                        selectable: true,
                        attributes: vec![],
                        status: None,
                    },
                    FolderRecord {
                        remote_name: "Archive".into(),
                        parent_remote_name: None,
                        name: "Archive".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Archive,
                        selectable: true,
                        attributes: vec!["\\Archive".into()],
                        status: None,
                    },
                ],
                "2026-10-18T12:00:00.000Z",
            )
            .unwrap();
        let folders = service.storage().mail_folders(&account_id).unwrap();
        let inbox_id = folders
            .iter()
            .find(|f| f.role == FolderRole::Inbox)
            .unwrap()
            .id
            .clone();
        let archive_id = folders
            .iter()
            .find(|f| f.role == FolderRole::Archive)
            .unwrap()
            .id
            .clone();
        let target = crate::storage::messages::SyncTarget {
            account_id: account_id.clone(),
            mailbox_source_id: source_id.clone(),
            folder_id: inbox_id.clone(),
            uid_validity: 1,
        };
        service
            .storage_mut()
            .ensure_generation(&target, "2026-10-18T12:00:00.000Z")
            .unwrap();
        service
            .storage_mut()
            .store_message_batch(
                &target,
                &[make_record(
                    42,
                    "bot@example.test",
                    "me@example.test",
                    "Auto archive me",
                    false,
                )],
                42,
            )
            .unwrap();
        service
            .storage_mut()
            .upsert_mail_rule(&UpsertMailRuleRequest {
                id: None,
                name: "Archive bot".into(),
                enabled: true,
                account_id: Some(account_id.clone()),
                match_mode: MailRuleMatchMode::All,
                conditions: vec![MailRuleCondition::From {
                    op: MailRuleTextOp::Contains,
                    values: vec!["bot@example.test".into()],
                }],
                actions: MailRuleActions {
                    skip_inbox: true,
                    ..Default::default()
                },
                stop_processing: false,
                keep_unresolved_folder: false,
            })
            .unwrap();

        let policy = crate::settings::ArchivePolicy {
            default_mode: crate::settings::ArchiveMode::Server,
            account_modes: std::collections::BTreeMap::new(),
        };
        let effects = service
            .storage_mut()
            .apply_incoming_rules_to_uids_with_policy(&target, &[42], Utc::now(), &policy)
            .unwrap();
        assert!(effects.wake_accounts.contains(&account_id));
        // The queued move must hide the arrival from notification rechecks at once.
        let arrived: String = service
            .storage()
            .db
            .query_row("SELECT id FROM messages WHERE uid = 42", [], |r| r.get(0))
            .unwrap();
        assert!(
            service
                .unread_inbox_email_ids(std::slice::from_ref(&arrived))
                .unwrap()
                .is_empty()
        );
        assert!(
            service
                .storage()
                .notification_header(&arrived)
                .unwrap()
                .is_none()
        );
        // A failed archive leaves the mail in the inbox, without trustworthy evidence.
        assert!(!effects.notifications.unverified.contains(&arrived));
        let moved_target: String = service
            .storage()
            .db
            .query_row("SELECT target_folder_id FROM message_moves", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(moved_target, archive_id);
        let local_archive_rows: i64 = service
            .storage()
            .db
            .query_row("SELECT COUNT(*) FROM message_archives", [], |r| r.get(0))
            .unwrap();
        assert_eq!(local_archive_rows, 0);
    }
}
