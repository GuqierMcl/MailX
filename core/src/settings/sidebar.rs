//! Customizable sidebar layout preferences (`layout.sidebar`).
//!
//! Item ids are opaque to core: the interface owns the built-in items and their
//! default zones, while unknown valid ids (written by a newer version) are kept
//! so a downgrade followed by an upgrade loses nothing.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

const MAX_IDS: usize = 32;
const MAX_ID_CHARS: usize = 32;
const MAX_PINNED_ORDER: usize = 64;
const MAX_PINNED_TOKEN_CHARS: usize = 80;
const MAX_ARCHIVED_PLACEMENTS: usize = 256;
const MAX_ARCHIVED_TOKEN_CHARS: usize = 128;

/// Four placement zones for top-level sidebar entries plus lower section
/// layout preferences.
///
/// Empty arrays mean "use the built-in defaults for any unassigned items".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct SidebarSettings {
    /// Item ids fixed in the non-scrolling top header (below Compose).
    pub header: Vec<String>,
    /// Item ids in the primary scrolling list.
    pub main: Vec<String>,
    /// Item ids tucked inside the collapsible "More" section.
    pub more: Vec<String>,
    /// Item ids hidden from the sidebar and folded rail.
    pub hidden: Vec<String>,
    /// Ordered lower sidebar section ids (e.g. `pinned`, `tags`, `mailboxes`, `localFolders`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub sections: Vec<String>,
    /// Lower sidebar section ids currently collapsed by the user
    /// (`pinned`, `tags`, `mailboxes`; `localFolders` uses per-account tree expansion).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub collapsed_sections: Vec<String>,
    /// Hide the lower `Tags` section when `true`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub hide_tags_section: bool,
    /// Canonical UUIDs of user tags pinned into the `Pinned` section.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub pinned_tag_ids: Vec<String>,
    /// Interleaved order tokens (`folder:<id>` / `tag:<uuid>`) for the `Pinned` section.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub pinned_order: Vec<String>,
    /// Per-account custom placement for the virtual `Archived` row in the account folder tree:
    /// maps account id -> `"__start__"` (before all root folders) or local root `folder_id`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[ts(as = "Option<BTreeMap<String, String>>", optional)]
    pub archived_placement: BTreeMap<String, String>,
}

impl SidebarSettings {
    /// Canonical form: malformed ids dropped, duplicates removed across all four
    /// zones in priority order (`header` -> `main` -> `more` -> `hidden`), at
    /// most [`MAX_IDS`] total ids kept, and `"inbox"` stripped from `more` and
    /// `hidden` so the primary inbox always remains visible.
    pub(super) fn normalized(self) -> Self {
        let mut seen: Vec<String> = Vec::new();
        let mut take_zone = |ids: Vec<String>, forbid_inbox: bool| -> Vec<String> {
            let mut kept = Vec::new();
            for id in ids {
                if seen.len() == MAX_IDS {
                    break;
                }
                if forbid_inbox && id == "inbox" {
                    continue;
                }
                if valid_id(&id) && !seen.contains(&id) {
                    seen.push(id.clone());
                    kept.push(id);
                }
            }
            kept
        };
        let header = take_zone(self.header, false);
        let main = take_zone(self.main, false);
        let more = take_zone(self.more, true);
        let hidden = take_zone(self.hidden, true);
        let sections = dedup_valid(self.sections, MAX_IDS, valid_id);
        let collapsed_sections = dedup_valid(self.collapsed_sections, MAX_IDS, valid_id);
        let pinned_tag_ids = dedup_valid(self.pinned_tag_ids, MAX_IDS, valid_uuid);
        let pinned_order = dedup_valid(self.pinned_order, MAX_PINNED_ORDER, valid_pinned_token);
        let mut archived_placement = BTreeMap::new();
        for (raw_account_id, raw_anchor) in self.archived_placement {
            let account_id = raw_account_id.trim();
            let anchor = raw_anchor.trim();
            if valid_archived_token(account_id) && valid_archived_token(anchor) {
                archived_placement.insert(account_id.to_owned(), anchor.to_owned());
            }
        }
        while archived_placement.len() > MAX_ARCHIVED_PLACEMENTS {
            archived_placement.pop_last();
        }
        Self {
            header,
            main,
            more,
            hidden,
            sections,
            collapsed_sections,
            hide_tags_section: self.hide_tags_section,
            pinned_tag_ids,
            pinned_order,
            archived_placement,
        }
    }
}

fn dedup_valid(
    items: Vec<String>,
    max_len: usize,
    predicate: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut kept = Vec::new();
    for item in items {
        if kept.len() == max_len {
            break;
        }
        if predicate(&item) && !kept.contains(&item) {
            kept.push(item);
        }
    }
    kept
}

/// A sidebar item id: ASCII letters, the first one lowercase, at most 32 characters.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_CHARS
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id.chars().all(|c| c.is_ascii_alphabetic())
}

fn valid_uuid(raw: &str) -> bool {
    Uuid::parse_str(raw)
        .ok()
        .is_some_and(|parsed| parsed.hyphenated().to_string() == raw)
}

fn valid_pinned_token(raw: &str) -> bool {
    if raw.len() > MAX_PINNED_TOKEN_CHARS || raw.chars().any(char::is_control) {
        return false;
    }
    if let Some(id) = raw.strip_prefix("tag:") {
        return valid_uuid(id);
    }
    if let Some(id) = raw.strip_prefix("folder:") {
        return !id.is_empty();
    }
    false
}

fn valid_archived_token(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= MAX_ARCHIVED_TOKEN_CHARS && !raw.chars().any(char::is_control)
}

/// Drops `sidebar` fields of the wrong type, so a hand-edited file loses only
/// that field.
pub(super) fn repair_sidebar(value: &mut serde_json::Value) {
    let Some(section) = value.as_object_mut() else {
        return;
    };
    section.retain(|key, v| match key.as_str() {
        "header" | "main" | "more" | "hidden" | "sections" | "collapsedSections"
        | "pinnedTagIds" | "pinnedOrder" => v
            .as_array()
            .is_some_and(|a| a.iter().all(serde_json::Value::is_string)),
        "hideTagsSection" => v.is_boolean(),
        "archivedPlacement" => v
            .as_object()
            .is_some_and(|m| m.values().all(serde_json::Value::is_string)),
        _ => true,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn defaults_are_empty_arrays() {
        let settings = SidebarSettings::default();
        assert!(settings.header.is_empty());
        assert!(settings.main.is_empty());
        assert!(settings.more.is_empty());
        assert!(settings.hidden.is_empty());
        let parsed: SidebarSettings = serde_json::from_value(json!({})).unwrap();
        assert_eq!(parsed, settings);
        assert_eq!(
            serde_json::to_value(&settings).unwrap(),
            json!({ "header": [], "main": [], "more": [], "hidden": [] })
        );
    }

    #[test]
    fn normalizing_deduplicates_across_zones_keeps_unknown_ids_and_protects_inbox() {
        let settings = SidebarSettings {
            header: ids(&["now", "Bad", "", "now", "futureView"]),
            main: ids(&["now", "unread", "starred", "in-box", "a1"]),
            more: ids(&["inbox", "archived", "unread", "junk"]),
            hidden: ids(&["inbox", "contacts", "junk", "ünï"]),
            ..SidebarSettings::default()
        }
        .normalized();
        assert_eq!(settings.header, ids(&["now", "futureView"]));
        assert_eq!(settings.main, ids(&["unread", "starred"]));
        assert_eq!(settings.more, ids(&["archived", "junk"]));
        assert_eq!(settings.hidden, ids(&["contacts"]));
    }

    #[test]
    fn normalizing_bounds_id_length_and_total_count() {
        let long = "a".repeat(MAX_ID_CHARS);
        let too_long = "a".repeat(MAX_ID_CHARS + 1);
        let many: Vec<String> = (0..40).map(|i| "b".repeat(i + 1)).collect();
        let settings = SidebarSettings {
            header: vec![long.clone(), too_long],
            main: many[..20].to_vec(),
            more: many[20..35].to_vec(),
            hidden: many[35..].to_vec(),
            ..SidebarSettings::default()
        }
        .normalized();
        let total = settings.header.len()
            + settings.main.len()
            + settings.more.len()
            + settings.hidden.len();
        assert_eq!(total, MAX_IDS);
        assert_eq!(settings.header, vec![long]);
        assert!(settings.hidden.is_empty());
    }

    #[test]
    fn repair_drops_only_wrong_typed_fields() {
        for (input, expected) in [
            (
                json!({ "header": 3, "main": ["inbox"], "more": ["junk"], "hidden": [] }),
                json!({ "main": ["inbox"], "more": ["junk"], "hidden": [] }),
            ),
            (
                json!({ "header": ["now", 1], "main": "inbox", "more": ["trash"], "extra": true }),
                json!({ "more": ["trash"], "extra": true }),
            ),
            (
                json!({ "hidden": null, "header": ["inbox"] }),
                json!({ "header": ["inbox"] }),
            ),
            (
                json!({ "sections": ["mailboxes", 42], "collapsedSections": ["tags"], "hideTagsSection": "yes", "pinnedTagIds": "not-arr", "pinnedOrder": ["folder:1"] }),
                json!({ "collapsedSections": ["tags"], "pinnedOrder": ["folder:1"] }),
            ),
            (
                json!({ "archivedPlacement": ["not-obj"], "header": ["inbox"] }),
                json!({ "header": ["inbox"] }),
            ),
            (
                json!({ "archivedPlacement": { "acc-1": 42 }, "main": ["unread"] }),
                json!({ "main": ["unread"] }),
            ),
            (
                json!({ "archivedPlacement": { "acc-1": "f-sent" }, "main": ["unread"] }),
                json!({ "archivedPlacement": { "acc-1": "f-sent" }, "main": ["unread"] }),
            ),
        ] {
            let mut value = input.clone();
            repair_sidebar(&mut value);
            assert_eq!(value, expected, "{input}");
        }
    }

    #[test]
    fn section_and_pinned_tag_fields_normalize_cleanly() {
        let tag_a = Uuid::new_v4().to_string();
        let tag_b = Uuid::new_v4().to_string();
        let settings = SidebarSettings {
            sections: ids(&["mailboxes", "tags", "mailboxes", "Bad!", "localFolders"]),
            collapsed_sections: ids(&["tags", "tags", "123"]),
            hide_tags_section: true,
            pinned_tag_ids: vec![
                tag_a.clone(),
                "not-a-uuid".into(),
                tag_a.clone(),
                tag_b.clone(),
            ],
            pinned_order: vec![
                format!("tag:{tag_a}"),
                "folder:inbox-1".into(),
                "folder:".into(),
                "tag:bad".into(),
                "other:123".into(),
                format!("tag:{tag_a}"),
            ],
            ..SidebarSettings::default()
        }
        .normalized();
        assert_eq!(
            settings.sections,
            ids(&["mailboxes", "tags", "localFolders"])
        );
        assert_eq!(settings.collapsed_sections, ids(&["tags"]));
        assert!(settings.hide_tags_section);
        assert_eq!(settings.pinned_tag_ids, vec![tag_a.clone(), tag_b]);
        assert_eq!(
            settings.pinned_order,
            vec![format!("tag:{tag_a}"), "folder:inbox-1".to_owned()]
        );
    }

    #[test]
    fn archived_placement_normalizes_trims_filters_and_caps_entries() {
        let mut raw = BTreeMap::new();
        raw.insert(" acc-1 ".into(), " f-sent ".into());
        raw.insert("acc-2".into(), "__start__".into());
        raw.insert("".into(), "f-1".into());
        raw.insert("acc-bad-val".into(), "   ".into());
        raw.insert("acc-ctrl".into(), "f\n1".into());
        raw.insert("acc-long".into(), "x".repeat(MAX_ARCHIVED_TOKEN_CHARS + 1));
        let settings = SidebarSettings {
            archived_placement: raw,
            ..SidebarSettings::default()
        }
        .normalized();
        assert_eq!(
            settings.archived_placement,
            BTreeMap::from([
                ("acc-1".into(), "f-sent".into()),
                ("acc-2".into(), "__start__".into()),
            ])
        );

        let mut many = BTreeMap::new();
        for i in 0..(MAX_ARCHIVED_PLACEMENTS + 10) {
            many.insert(format!("acc-{i:04}"), format!("folder-{i:04}"));
        }
        let capped = SidebarSettings {
            archived_placement: many,
            ..SidebarSettings::default()
        }
        .normalized();
        assert_eq!(capped.archived_placement.len(), MAX_ARCHIVED_PLACEMENTS);
        assert!(capped.archived_placement.contains_key("acc-0000"));
        assert!(!capped.archived_placement.contains_key("acc-0260"));
    }
}
