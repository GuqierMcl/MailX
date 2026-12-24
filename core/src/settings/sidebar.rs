//! Customizable sidebar layout preferences (`layout.sidebar`).
//!
//! Item ids are opaque to core: the interface owns the built-in items and their
//! default zones, while unknown valid ids (written by a newer version) are kept
//! so a downgrade followed by an upgrade loses nothing.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

const MAX_IDS: usize = 32;
const MAX_ID_CHARS: usize = 32;

/// Four placement zones for top-level sidebar entries.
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
        Self {
            header,
            main,
            more,
            hidden,
        }
    }
}

/// A sidebar item id: ASCII letters, the first one lowercase, at most 32 characters.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_CHARS
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id.chars().all(|c| c.is_ascii_alphabetic())
}

/// Drops `sidebar` fields of the wrong type, so a hand-edited file loses only
/// that field.
pub(super) fn repair_sidebar(value: &mut serde_json::Value) {
    let Some(section) = value.as_object_mut() else {
        return;
    };
    section.retain(|key, v| match key.as_str() {
        "header" | "main" | "more" | "hidden" => v
            .as_array()
            .is_some_and(|a| a.iter().all(serde_json::Value::is_string)),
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
        ] {
            let mut value = input.clone();
            repair_sidebar(&mut value);
            assert_eq!(value, expected, "{input}");
        }
    }
}
