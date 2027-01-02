//! Custom collapsible account groups (`layout.accountGroups` / `layout.accountTreeOrder`).
//!
//! Groups live on `LayoutSettings` (never inside `SidebarSettings`) so older
//! clients and mobile builds that patch `layout.sidebar` preserve them intact.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use super::{MAX_ACCOUNT_ORDER, normalize_accent_color};

pub const MAX_ACCOUNT_GROUPS: usize = 64;
pub const MAX_ACCOUNT_GROUP_NAME_CHARS: usize = 40;
pub const MAX_ACCOUNT_TREE_ORDER: usize = 320;

/// One custom collapsible group in the sidebar's Mailboxes section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountGroup {
    #[ts(type = "string")]
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    #[ts(type = "string[]")]
    pub account_ids: Vec<Uuid>,
}

impl AccountGroup {
    /// Sentinel retained during deserialization so field validation / recovery
    /// handles only `layout.accountGroups` instead of discarding all settings.
    pub(super) fn invalid_sentinel() -> Self {
        Self {
            id: Uuid::nil(),
            name: String::new(),
            color: None,
            account_ids: Vec::new(),
        }
    }
}

/// Validates and canonicalizes `layout.accountGroups`:
/// - bounded group count (`<= 64`) and unique `id`
/// - trimmed non-empty name (`<= 40` chars, no control chars)
/// - optional `#rrggbb` color (`""` normalized to `None`)
/// - deduplicated member UUIDs with strict cross-group mutual exclusion
/// - total member count across all groups `<= MAX_ACCOUNT_ORDER`
pub(super) fn normalize_account_groups(groups: &[AccountGroup]) -> Option<Vec<AccountGroup>> {
    if groups.len() > MAX_ACCOUNT_GROUPS {
        return None;
    }
    let mut seen_group_ids = HashSet::with_capacity(groups.len());
    let mut seen_member_ids = HashSet::new();
    let mut total_members = 0usize;
    let mut out = Vec::with_capacity(groups.len());
    for group in groups {
        if !seen_group_ids.insert(group.id) {
            return None;
        }
        let name = group.name.trim().to_owned();
        if name.is_empty()
            || name.chars().count() > MAX_ACCOUNT_GROUP_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            return None;
        }
        let color = match group.color.as_deref() {
            None => None,
            Some(raw) => {
                let normalized = normalize_accent_color(raw)?;
                (!normalized.is_empty()).then_some(normalized)
            }
        };
        let mut account_ids = Vec::with_capacity(group.account_ids.len());
        let mut seen_in_group = HashSet::with_capacity(group.account_ids.len());
        for &account_id in &group.account_ids {
            if !seen_in_group.insert(account_id) {
                continue;
            }
            // Mutual exclusion: one account may belong to at most one group.
            if !seen_member_ids.insert(account_id) {
                return None;
            }
            total_members = total_members.checked_add(1)?;
            if total_members > MAX_ACCOUNT_ORDER {
                return None;
            }
            account_ids.push(account_id);
        }
        out.push(AccountGroup {
            id: group.id,
            name,
            color,
            account_ids,
        });
    }
    Some(out)
}

/// Validates and canonicalizes `layout.accountTreeOrder` against the already
/// normalized `account_groups`.
pub(super) fn normalize_account_tree_order(
    items: &[String],
    groups: &[AccountGroup],
) -> Option<Vec<String>> {
    if items.len() > MAX_ACCOUNT_TREE_ORDER {
        return None;
    }
    let valid_group_ids: HashSet<Uuid> = groups.iter().map(|group| group.id).collect();
    let grouped_account_ids: HashSet<Uuid> = groups
        .iter()
        .flat_map(|group| group.account_ids.iter().copied())
        .collect();
    let mut seen = HashSet::with_capacity(items.len());
    let mut out = Vec::with_capacity(items.len());
    let mut account_count = 0usize;
    for raw in items {
        let trimmed = raw.trim();
        let (kind, uuid_text) = if let Some(rest) = trimmed.strip_prefix("group:") {
            ("group", rest)
        } else if let Some(rest) = trimmed.strip_prefix("account:") {
            ("account", rest)
        } else {
            return None;
        };
        let parsed = Uuid::parse_str(uuid_text.trim()).ok()?;
        let canonical = format!("{kind}:{parsed}");
        if !seen.insert(canonical.clone()) {
            continue;
        }
        if kind == "group" {
            if !valid_group_ids.contains(&parsed) {
                continue;
            }
        } else {
            if grouped_account_ids.contains(&parsed) {
                continue;
            }
            account_count = account_count.checked_add(1)?;
            if account_count > MAX_ACCOUNT_ORDER {
                return None;
            }
        }
        out.push(canonical);
    }
    // Canonical empty-groups rule: when no groups exist, keep `accountTreeOrder`
    // empty so `accountOrder` remains the single source of truth.
    if groups.is_empty() {
        return Some(Vec::new());
    }
    for group in groups {
        let token = format!("group:{}", group.id);
        if seen.insert(token.clone()) {
            out.push(token);
        }
    }
    (out.len() <= MAX_ACCOUNT_TREE_ORDER).then_some(out)
}

/// Lossless file-recovery variant for `layout.accountGroups`:
/// keeps valid groups and uses first-wins cross-group member deduplication
/// instead of discarding every group when a single entry is malformed.
pub(super) fn sanitize_account_groups(groups: &[AccountGroup]) -> Vec<AccountGroup> {
    let mut seen_group_ids = HashSet::new();
    let mut seen_member_ids = HashSet::new();
    let mut total_members = 0usize;
    let mut out = Vec::new();
    for group in groups {
        if out.len() >= MAX_ACCOUNT_GROUPS {
            break;
        }
        let name = group.name.trim().to_owned();
        if name.is_empty()
            || name.chars().count() > MAX_ACCOUNT_GROUP_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            continue;
        }
        if !seen_group_ids.insert(group.id) {
            continue;
        }
        let color = group
            .color
            .as_deref()
            .and_then(normalize_accent_color)
            .filter(|normalized| !normalized.is_empty());
        let mut account_ids = Vec::new();
        for &account_id in &group.account_ids {
            if total_members >= MAX_ACCOUNT_ORDER {
                break;
            }
            if seen_member_ids.insert(account_id) {
                total_members += 1;
                account_ids.push(account_id);
            }
        }
        out.push(AccountGroup {
            id: group.id,
            name,
            color,
            account_ids,
        });
    }
    out
}

/// Lossless file-recovery variant for `layout.accountTreeOrder`.
pub(super) fn sanitize_account_tree_order(
    items: &[String],
    groups: &[AccountGroup],
) -> Vec<String> {
    if groups.is_empty() {
        return Vec::new();
    }
    let valid_group_ids: HashSet<Uuid> = groups.iter().map(|group| group.id).collect();
    let grouped_account_ids: HashSet<Uuid> = groups
        .iter()
        .flat_map(|group| group.account_ids.iter().copied())
        .collect();
    let max_accounts = MAX_ACCOUNT_ORDER.min(MAX_ACCOUNT_TREE_ORDER.saturating_sub(groups.len()));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut account_count = 0usize;
    for raw in items {
        let trimmed = raw.trim();
        let (kind, uuid_text) = if let Some(rest) = trimmed.strip_prefix("group:") {
            ("group", rest)
        } else if let Some(rest) = trimmed.strip_prefix("account:") {
            ("account", rest)
        } else {
            continue;
        };
        let Ok(parsed) = Uuid::parse_str(uuid_text.trim()) else {
            continue;
        };
        let canonical = format!("{kind}:{parsed}");
        if !seen.insert(canonical.clone()) {
            continue;
        }
        if kind == "group" {
            if !valid_group_ids.contains(&parsed) {
                continue;
            }
        } else {
            if grouped_account_ids.contains(&parsed) || account_count >= max_accounts {
                continue;
            }
            account_count += 1;
        }
        out.push(canonical);
        if out.len() >= MAX_ACCOUNT_TREE_ORDER {
            break;
        }
    }
    for group in groups {
        let token = format!("group:{}", group.id);
        if out.len() >= MAX_ACCOUNT_TREE_ORDER {
            break;
        }
        if seen.insert(token.clone()) {
            out.push(token);
        }
    }
    out
}

/// Route malformed values through field validation; file loading then
/// recovers just this preference instead of discarding all other settings.
pub(super) fn deserialize_account_groups<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<AccountGroup>, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Array(items) => items
            .into_iter()
            .map(|item| {
                serde_json::from_value(item).unwrap_or_else(|_| AccountGroup::invalid_sentinel())
            })
            .collect(),
        _ => vec![AccountGroup::invalid_sentinel()],
    })
}

pub(super) fn deserialize_account_groups_patch<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<AccountGroup>>, D::Error> {
    deserialize_account_groups(deserializer).map(Some)
}

pub(super) fn deserialize_account_tree_order<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Array(items) => items
            .into_iter()
            .map(|item| match item {
                serde_json::Value::String(s) => s,
                _ => String::new(),
            })
            .collect(),
        _ => vec![String::new()],
    })
}

pub(super) fn deserialize_account_tree_order_patch<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    deserialize_account_tree_order(deserializer).map(Some)
}
