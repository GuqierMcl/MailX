//! Local-only user mail tags shared across accounts and protocols.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Preset identification colors shared with accounts and auto-cycled when agents create tags.
pub const TAG_PRESET_COLORS: [&str; 8] = [
    "#2563eb", "#16a34a", "#d97706", "#dc2626", "#7c3aed", "#db2777", "#0891b2", "#475569",
];

/// Maximum number of messages one tag update request may change.
pub const MAX_TAG_BATCH: usize = 500;

/// Maximum UTF-8 character count of a tag name after trimming.
pub const MAX_TAG_NAME_CHARS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailTag {
    pub id: String,
    pub name: String,
    pub color: String,
    #[ts(type = "number")]
    pub sort_order: i32,
    #[ts(type = "number")]
    pub unread_count: u32,
    #[ts(type = "number")]
    pub total_count: u32,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateMailTagRequest {
    pub name: String,
    pub color: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateMailTagRequest {
    pub id: String,
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub color: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReorderMailTagsRequest {
    pub tag_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetEmailTagsRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub undo_version: Option<String>,
    pub email_ids: Vec<String>,
    #[serde(default)]
    pub add_tag_ids: Vec<String>,
    #[serde(default)]
    pub remove_tag_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetEmailTagsOutcome {
    #[ts(type = "number")]
    pub processed_count: u32,
    #[ts(type = "number")]
    pub changed_count: u32,
    pub skipped_ids: Vec<String>,
}
